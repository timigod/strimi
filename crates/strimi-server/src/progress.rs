//! Turns what the other programs know about a title into the one thing somebody
//! is told about it. The same facts at the same moment always say the same.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::media::MediaType;

/// How long a new request is looked for before it counts as not found yet.
pub const SEARCH_SECONDS: i64 = 90;
/// A show can be started with this many episodes while the rest arrive.
pub const READY_EPISODES: i64 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// Not out yet.
    Upcoming,
    Searching,
    Queued,
    Downloading,
    Importing,
    Ready,
    /// Not found yet.
    Waiting,
    Stuck,
    Failed,
}

impl Phase {
    pub const fn message(self) -> &'static str {
        match self {
            Self::Upcoming => "Not out yet",
            Self::Queued => "Waiting in queue",
            Self::Searching => "Looking for it",
            Self::Downloading => "Downloading",
            Self::Importing => "Adding to the library",
            Self::Ready => "Ready to watch",
            Self::Waiting => "Not found yet",
            Self::Stuck => "Taking longer than usual",
            Self::Failed => "This did not work",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Queued,
    Downloading,
    Finishing,
    Stuck,
}

/// One file on its way.
#[derive(Clone, Debug)]
pub struct Transfer {
    pub episode: Option<i64>,
    pub season: Option<i64>,
    pub size: f64,
    pub left: f64,
    pub ends_at: Option<i64>,
    pub state: State,
}

/// How a download client and the program that watches it describe a transfer.
#[derive(Clone, Copy, Debug, Default)]
pub struct Said<'a> {
    pub status: &'a str,
    pub tracked: &'a str,
    pub tracked_status: &'a str,
    pub error: &'a str,
    pub size: f64,
    pub left: f64,
}

pub fn transfer_state(said: Said) -> State {
    let [status, tracked, health, error] =
        [said.status, said.tracked, said.tracked_status, said.error].map(str::to_ascii_lowercase);
    let broken = matches!(
        status.as_str(),
        "failed" | "warning" | "downloadclientunavailable"
    ) || health == "warning"
        || error.contains("stalled")
        || tracked == "importblocked"
        || tracked.starts_with("failed");
    if broken {
        return State::Stuck;
    }
    if said.size <= 0.0 {
        return State::Queued;
    }
    let all_here = said.left <= 0.0;
    match (status.as_str(), tracked.as_str()) {
        (_, "importpending" | "importing") => State::Finishing,
        ("downloading", _) if !all_here => State::Downloading,
        ("downloading" | "completed", _) | (_, "imported") if all_here => State::Finishing,
        _ => State::Queued,
    }
}

/// Seconds in `[days.]hours:minutes:seconds`, if that is more than none.
pub fn time_span(text: &str) -> Option<i64> {
    let (days, clock) = match text.split_once(':')?.0.split_once('.') {
        Some((days, _)) => (days.parse().ok()?, &text[days.len() + 1..]),
        None => (0, text),
    };
    let clock = clock.split('.').next()?;
    let parts: Vec<i64> = clock
        .split(':')
        .map(|part| part.parse().ok().filter(|part| *part >= 0))
        .collect::<Option<_>>()?;
    let [hours, minutes, seconds] = parts[..] else {
        return None;
    };
    let all = ((days * 24 + hours) * 60 + minutes) * 60 + seconds;
    (all > 0).then_some(all)
}

fn fraction(transfer: &Transfer) -> f64 {
    if transfer.size <= 0.0 {
        return 0.0;
    }
    if transfer.state == State::Finishing {
        return 1.0;
    }
    (1.0 - transfer.left / transfer.size).clamp(0.0, 1.0)
}

fn combined(transfers: &[Transfer]) -> Option<State> {
    let has = |state| transfers.iter().any(|transfer| transfer.state == state);
    if transfers.is_empty() {
        None
    } else if has(State::Downloading) || (has(State::Queued) && has(State::Finishing)) {
        Some(State::Downloading)
    } else if has(State::Queued) {
        Some(State::Queued)
    } else if has(State::Finishing) {
        Some(State::Finishing)
    } else {
        Some(State::Stuck)
    }
}

#[derive(Clone, Debug)]
pub struct Facts {
    pub media_type: MediaType,
    /// The request itself was turned down further along.
    pub failed: bool,
    /// Everything that was asked for is said to be there.
    pub available: bool,
    /// The library has something that can be opened.
    pub watchable: bool,
    /// The requester already had episodes and asked for the missing ones.
    pub refilling: bool,
    /// Episodes on disk, and how many are out, in the seasons asked for. A film
    /// is one of one.
    pub done: i64,
    pub total: i64,
    pub released: bool,
    /// When it was last asked for or looked for.
    pub requested_at: i64,
    pub transfers: Vec<Transfer>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Progress {
    pub phase: Phase,
    pub percent: Option<i64>,
    pub seconds_left: Option<i64>,
    /// Ready to start, with more still arriving.
    pub more: bool,
}

/// Shows count whole episodes, so the number never jumps back as one follows
/// another. It only says a hundred when the title is there.
fn percent(facts: &Facts) -> i64 {
    let share = if facts.media_type == MediaType::Tv && facts.total > 0 {
        // The further one along counts, when an episode is on its way twice.
        let mut best: HashMap<(Option<i64>, i64), f64> = HashMap::new();
        for (at, transfer) in (0..).zip(&facts.transfers) {
            // One without a number is some episode of its own.
            let place = transfer.episode.map_or((None, -1 - at), |n| {
                (Some(n), transfer.season.unwrap_or_default())
            });
            let share = best.entry(place).or_default();
            *share = share.max(fraction(transfer));
        }
        let mut shares: Vec<f64> = best.into_values().collect();
        shares.sort_by(|a, b| b.total_cmp(a));
        let missing = usize::try_from(facts.total - facts.done).unwrap_or(0);
        let arriving: f64 = shares.iter().take(missing).sum();
        (facts.done as f64 + arriving) / facts.total as f64
    } else {
        let size: f64 = facts.transfers.iter().map(|transfer| transfer.size).sum();
        let arrived: f64 = (facts.transfers.iter())
            .map(|transfer| transfer.size * fraction(transfer))
            .sum();
        if size > 0.0 { arrived / size } else { 0.0 }
    };
    // 0.29 * 100 lands a hair below 29.
    ((share * 100.0 + 1e-6) as i64).clamp(0, 99)
}

fn seconds_left(transfers: &[Transfer], now: i64) -> Option<i64> {
    let moving = |transfer: &&Transfer| {
        transfer.state == State::Downloading && transfer.left > 0.0 && transfer.left < transfer.size
    };
    let ends: Option<Vec<i64>> = (transfers.iter())
        .filter(moving)
        .map(|transfer| transfer.ends_at)
        .collect();
    let left = ends?.into_iter().max()? - now;
    (left > 0).then_some(left)
}

pub fn progress(facts: &Facts, now: i64) -> Progress {
    let say = |phase| Progress {
        phase,
        percent: None,
        seconds_left: None,
        more: false,
    };
    let is_movie = facts.media_type == MediaType::Movie;
    let state = combined(&facts.transfers);
    let complete = if is_movie {
        facts.done > 0 || facts.available
    } else {
        !facts.refilling && facts.done > 0 && facts.done >= facts.total
    };
    if complete {
        // The file is there. The library may still have to notice it.
        let phase = if facts.watchable {
            Phase::Ready
        } else {
            Phase::Downloading
        };
        return Progress {
            percent: Some(100),
            ..say(phase)
        };
    }
    let enough = facts.done >= READY_EPISODES || (facts.done >= 1 && facts.transfers.is_empty());
    let on_its_way = Progress {
        percent: Some(percent(facts)),
        seconds_left: seconds_left(&facts.transfers, now),
        ..say(Phase::Downloading)
    };
    if !is_movie
        && !facts.refilling
        && facts.watchable
        && (enough || (facts.available && facts.total == 0))
    {
        return Progress {
            phase: Phase::Ready,
            more: state.is_some_and(|state| state != State::Stuck),
            ..on_its_way
        };
    }
    match state {
        Some(State::Stuck) => Progress {
            phase: Phase::Stuck,
            ..on_its_way
        },
        Some(State::Finishing) => Progress {
            percent: Some(100),
            ..say(Phase::Downloading)
        },
        Some(_) => on_its_way,
        None if facts.failed => say(Phase::Failed),
        None if !facts.released => say(Phase::Upcoming),
        None if now - facts.requested_at < SEARCH_SECONDS => say(Phase::Searching),
        None => say(Phase::Waiting),
    }
}

/// Whether somebody has as many titles waiting as they may. Asking again for
/// one of them, or for one they have started, takes no more room.
pub fn at_limit<T: Eq + std::hash::Hash>(
    title: &T,
    limit: usize,
    requested: &HashSet<T>,
    started: &HashSet<T>,
    excluded: &HashSet<T>,
) -> bool {
    if started.contains(title) || (requested.contains(title) && !excluded.contains(title)) {
        return false;
    }
    let waits = |title: &&T| !started.contains(*title) && !excluded.contains(*title);
    requested.iter().filter(waits).count() >= limit
}

/// What to do about having too many titles waiting.
pub fn limit_message(count: usize, cancellable: bool, playable: usize) -> String {
    if cancellable {
        return format!(
            "You have {count} titles waiting to be watched. Start watching one or cancel a pending request to add another."
        );
    }
    if playable >= count {
        return format!(
            "You have {count} titles ready to watch. Start watching one to add another."
        );
    }
    if playable > 0 {
        return format!(
            "You have {count} titles waiting to be watched. Start watching one that is ready to add another."
        );
    }
    format!(
        "You have {count} titles waiting to be watched. Once one is ready, start watching it to add another."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transfer(state: State, size: f64, left: f64) -> Transfer {
        Transfer {
            episode: None,
            season: None,
            size,
            left,
            ends_at: None,
            state,
        }
    }

    fn facts(media_type: MediaType) -> Facts {
        Facts {
            media_type,
            failed: false,
            available: false,
            watchable: false,
            refilling: false,
            done: 0,
            total: 0,
            released: true,
            requested_at: 0,
            transfers: Vec::new(),
        }
    }

    #[test]
    fn a_transfer_has_one_state() {
        for (status, tracked, health, error, left, expected) in [
            (
                "downloading",
                "downloading",
                "ok",
                "",
                5.0,
                State::Downloading,
            ),
            (
                "Downloading",
                "downloading",
                "Warning",
                "",
                5.0,
                State::Stuck,
            ),
            ("warning", "", "", "", 5.0, State::Stuck),
            (
                "downloading",
                "",
                "",
                "The download is stalled",
                5.0,
                State::Stuck,
            ),
            ("completed", "importBlocked", "ok", "", 0.0, State::Stuck),
            ("completed", "failedPending", "ok", "", 0.0, State::Stuck),
            (
                "completed",
                "importPending",
                "ok",
                "",
                0.0,
                State::Finishing,
            ),
            (
                "downloading",
                "downloading",
                "ok",
                "",
                0.0,
                State::Finishing,
            ),
            ("completed", "downloading", "ok", "", 3.0, State::Queued),
            ("paused", "downloading", "ok", "", 5.0, State::Queued),
        ] {
            let said = Said {
                status,
                tracked,
                tracked_status: health,
                error,
                size: 10.0,
                left,
            };
            assert_eq!(
                transfer_state(said),
                expected,
                "{status} {tracked} {health}"
            );
        }
        let empty = Said {
            status: "downloading",
            ..Said::default()
        };
        assert_eq!(transfer_state(empty), State::Queued);
    }

    #[test]
    fn spans_become_seconds() {
        for (text, expected) in [
            ("00:01:05", Some(65)),
            ("1.02:00:00", Some(93_600)),
            ("00:00:10.1234567", Some(10)),
            ("1.00:00:10.5", Some(86_410)),
            ("00:00:00", None),
            ("soon", None),
            ("10:00", None),
            ("-1:00:00", None),
        ] {
            assert_eq!(time_span(text), expected, "{text}");
        }
    }

    #[test]
    fn a_film_goes_from_looked_for_to_ready() {
        let mut film = facts(MediaType::Movie);
        assert_eq!(progress(&film, 10).phase, Phase::Searching);
        assert_eq!(progress(&film, SEARCH_SECONDS).phase, Phase::Waiting);
        film.released = false;
        assert_eq!(progress(&film, 10).phase, Phase::Upcoming);
        film.released = true;
        film.failed = true;
        assert_eq!(progress(&film, 10).phase, Phase::Failed);
        let mut one = transfer(State::Downloading, 100.0, 71.0);
        one.ends_at = Some(70);
        film.transfers = vec![one];
        let on_its_way = progress(&film, 10);
        assert_eq!(on_its_way.phase, Phase::Downloading);
        assert_eq!(
            (on_its_way.percent, on_its_way.seconds_left),
            (Some(29), Some(60))
        );
        film.transfers[0].state = State::Stuck;
        assert_eq!(progress(&film, 10).phase, Phase::Stuck);
        film.done = 1;
        assert_eq!(progress(&film, 10).phase, Phase::Downloading);
        film.watchable = true;
        let ready = progress(&film, 10);
        assert_eq!((ready.phase, ready.percent), (Phase::Ready, Some(100)));
    }

    #[test]
    fn a_show_can_start_before_all_of_it_is_there() {
        let mut show = Facts {
            total: 10,
            done: 1,
            watchable: true,
            ..facts(MediaType::Tv)
        };
        // One episode with nothing else on its way is all there is to watch.
        assert_eq!(progress(&show, 1000).phase, Phase::Ready);
        show.transfers = vec![transfer(State::Downloading, 10.0, 5.0)];
        let early = progress(&show, 1000);
        assert_eq!((early.phase, early.percent), (Phase::Downloading, Some(15)));
        show.done = 2;
        let started = progress(&show, 1000);
        assert_eq!((started.phase, started.more), (Phase::Ready, true));
        assert_eq!(started.percent, Some(25));
        show.done = 10;
        show.transfers.clear();
        let all = progress(&show, 1000);
        assert_eq!(
            (all.phase, all.percent, all.more),
            (Phase::Ready, Some(100), false)
        );
    }

    #[test]
    fn an_episode_on_its_way_twice_counts_once() {
        let mut show = Facts {
            total: 4,
            done: 1,
            ..facts(MediaType::Tv)
        };
        let twice = |left| Transfer {
            episode: Some(2),
            ..transfer(State::Downloading, 10.0, left)
        };
        show.transfers = vec![twice(10.0), twice(5.0)];
        assert_eq!(percent(&show), 37);
        // More on its way than is missing never says more than there is.
        show.done = 3;
        show.transfers = vec![transfer(State::Finishing, 1.0, 0.0); 3];
        assert_eq!(percent(&show), 99);
    }

    #[test]
    fn only_titles_nobody_started_take_room() {
        let set = |titles: &[&'static str]| titles.iter().copied().collect::<HashSet<_>>();
        let requested = set(&["a", "b", "c"]);
        let none = set(&[]);
        assert!(at_limit(&"d", 3, &requested, &none, &none));
        assert!(!at_limit(&"d", 3, &requested, &set(&["a"]), &none));
        assert!(!at_limit(&"d", 3, &requested, &none, &set(&["b"])));
        assert!(!at_limit(&"a", 3, &requested, &none, &none));
        assert!(!at_limit(&"d", 3, &requested, &set(&["d"]), &none));
    }

    #[test]
    fn the_limit_says_what_to_do() {
        assert!(limit_message(5, true, 0).contains("cancel a pending request"));
        assert!(limit_message(5, false, 5).contains("5 titles ready to watch"));
        assert!(limit_message(5, false, 2).contains("one that is ready"));
        assert!(limit_message(5, false, 0).contains("Once one is ready"));
    }
}
