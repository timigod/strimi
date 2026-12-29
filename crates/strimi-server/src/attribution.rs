//! Who a title is there for: the names the owner sees, whose titles come first,
//! and what counts as having started one. Nothing here asks anybody anything.

use std::collections::HashSet;

/// `Aleph`, `Aleph, Tade`, or `Aleph + 2 others`. Only ever shown to the owner.
/// With `full` everybody is named, for the page of one title.
pub fn format_added_by<S: AsRef<str>>(
    names: impl IntoIterator<Item = S>,
    full: bool,
) -> Option<String> {
    let mut seen = HashSet::new();
    let names: Vec<String> = names
        .into_iter()
        .map(|name| name.as_ref().trim().to_owned())
        .filter(|name| !name.is_empty() && seen.insert(name.to_lowercase()))
        .collect();
    match names.as_slice() {
        [] => None,
        [first, rest @ ..] if !full && rest.len() > 1 => {
            Some(format!("{first} + {} others", rest.len()))
        }
        names => Some(names.join(", ")),
    }
}

/// Puts up to two of somebody's own titles first and leaves the rest as they
/// came, newest first. `key` names a title, and each is kept once.
pub fn recent_for_viewer<T>(
    items: Vec<T>,
    key: impl Fn(&T) -> String,
    is_theirs: impl Fn(&T) -> bool,
) -> Vec<T> {
    let mut seen = HashSet::new();
    let (mut leading, mut rest) = (Vec::new(), Vec::new());
    for item in items {
        if !seen.insert(key(&item)) {
            continue;
        }
        if leading.len() < 2 && is_theirs(&item) {
            leading.push(item);
        } else {
            rest.push(item);
        }
    }
    leading.append(&mut rest);
    leading
}

/// What the media server says somebody has seen of a title.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen {
    pub played: bool,
    pub position_ticks: i64,
    pub percent: f64,
    /// How many episodes there are, and how many they have yet to see.
    pub episodes: i64,
    pub unplayed: Option<i64>,
}

/// A few seconds are enough. So is one episode of a show.
pub fn has_started(seen: Seen) -> bool {
    seen.played
        || seen.position_ticks > 0
        || seen.percent > 0.0
        || (seen.episodes > 0 && seen.unplayed.is_some_and(|left| left < seen.episodes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short_and_said_once() {
        for (names, full, expected) in [
            (&[][..], false, None),
            (&["", "  "], false, None),
            (&["Aleph"], false, Some("Aleph")),
            (&["Aleph", " aleph ", "Tade"], false, Some("Aleph, Tade")),
            (&["Aleph", "Tade", "Ada"], false, Some("Aleph + 2 others")),
            (&["Aleph", "Tade", "Ada"], true, Some("Aleph, Tade, Ada")),
        ] {
            assert_eq!(format_added_by(names, full).as_deref(), expected);
        }
    }

    #[test]
    fn two_of_their_own_come_first() {
        let items = vec!["a", "b", "MINE1", "c", "a", "MINE2", "MINE3"];
        let own = |item: &&str| item.starts_with("MINE");
        assert_eq!(
            recent_for_viewer(items, |item| (*item).to_owned(), own),
            ["MINE1", "MINE2", "a", "b", "c", "MINE3"]
        );
    }

    #[test]
    fn a_moment_or_an_episode_is_a_start() {
        let seen = Seen::default();
        assert!(!has_started(seen));
        assert!(has_started(Seen {
            played: true,
            ..seen
        }));
        assert!(has_started(Seen {
            position_ticks: 1,
            ..seen
        }));
        assert!(has_started(Seen {
            percent: 0.1,
            ..seen
        }));
        let show = |unplayed| Seen {
            episodes: 8,
            unplayed,
            ..seen
        };
        assert!(has_started(show(Some(7))));
        assert!(!has_started(show(Some(8))));
        assert!(!has_started(show(None)));
        assert!(!has_started(Seen {
            unplayed: Some(0),
            ..seen
        }));
    }
}
