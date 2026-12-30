//! Viewer-visible files determine playability. Catalog and request data can
//! prove a gap or a finale, but can never supply a playback id.
use crate::{
    app::App,
    auth::Session,
    catalog::{Detail, Episode},
    continue_watching::still,
    error::Result,
    library::{place_in, require_item_id},
    media::Title,
    progress::State,
    requests::{Desk, can_retry},
    shelf::Shelf,
    upstream::{Item, LibraryItem, Viewer},
    util::{now, today},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Gap {
    pub series_id: String,
    pub tmdb_id: Option<i64>,
    pub season_number: i64,
    pub episode_number: i64,
    title: Option<String>,
    pub phase: &'static str,
    air_date: Option<String>,
    can_retry: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Ready {
    pub item_id: String,
    series_id: String,
    tmdb_id: Option<i64>,
    pub title: String,
    series_title: String,
    pub season_number: i64,
    pub episode_number: i64,
    pub duration_ms: i64,
    pub still_url: Option<String>,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Next {
    #[serde(rename = "nextEpisode")]
    Ready(Ready),
    #[serde(rename = "nextEpisodeGap")]
    Blocked(Gap),
    Finale(Value),
    #[default]
    #[serde(skip)]
    Unknown,
}

impl Next {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Ready(item) => Some(&item.item_id),
            _ => None,
        }
    }
    pub fn gap(&self) -> Option<&Gap> {
        match self {
            Self::Blocked(gap) => Some(gap),
            _ => None,
        }
    }
    pub fn known(self) -> Option<Self> {
        (!matches!(self, Self::Unknown)).then_some(self)
    }
}

#[derive(Default)]
struct Season {
    planned: i64,
    aired: Option<i64>,
    starts: Option<String>,
    rows: BTreeMap<i64, Episode>,
    active: HashSet<Option<i64>>,
}

#[derive(Default)]
struct Guide {
    series: String,
    name: String,
    title: Option<Title>,
    seasons: BTreeMap<i64, Season>,
    standalone: bool,
    totals_available: bool,
    catalog_read: bool,
    ended: bool,
    can_retry: bool,
    day: String,
}

impl Guide {
    fn include(&mut self, detail: &Detail) {
        self.catalog_read = true;
        self.ended = detail.ended;
        for s in &detail.seasons {
            let info = self.seasons.entry(s.number).or_default();
            info.planned = info.planned.max(s.episodes);
            info.starts.clone_from(&s.air_date);
        }
    }

    fn gap(&self, sn: i64, ep: i64) -> Gap {
        let season = self.seasons.get(&sn);
        let row = season.and_then(|s| s.rows.get(&ep));
        let date = row
            .and_then(|r| r.air_date.clone())
            .or_else(|| season.filter(|_| ep == 1)?.starts.clone());
        let upcoming = date.as_ref().map_or_else(
            || season.is_some_and(|s| s.planned >= ep && s.aired.is_some_and(|a| a < ep)),
            |d| d > &self.day,
        );
        let active =
            season.is_some_and(|s| s.active.contains(&None) || s.active.contains(&Some(ep)));
        Gap {
            series_id: self.series.clone(),
            tmdb_id: self.title.map(|t| t.tmdb_id),
            season_number: sn,
            episode_number: ep,
            title: row.map(|r| r.title.clone()),
            phase: if upcoming {
                "upcoming"
            } else if active {
                "acquiring"
            } else {
                "missing"
            },
            air_date: date,
            can_retry: self.can_retry && !upcoming && !active,
        }
    }

    fn ready(&self, item: &LibraryItem) -> Next {
        let (Some(season_number), Some(episode_number)) = (item.season, item.number) else {
            return Next::Unknown;
        };
        Next::Ready(Ready {
            item_id: item.id.clone(),
            series_id: self.series.clone(),
            tmdb_id: self.title.map(|t| t.tmdb_id),
            title: item
                .name
                .clone()
                .unwrap_or_else(|| format!("Episode {episode_number}")),
            series_title: item
                .series_name
                .clone()
                .unwrap_or_else(|| self.name.clone()),
            season_number,
            episode_number,
            duration_ms: item.run_time_ticks.unwrap_or(0) / 10_000,
            still_url: still(item),
        })
    }

    // End zero denotes an unstarted season. The list is sorted by show order.
    fn resolve(&self, files: &[LibraryItem], sn: i64, end: i64) -> Next {
        let (Some(ep), Some(next)) = (end.checked_add(1), sn.checked_add(1)) else {
            return Next::Unknown;
        };
        let covers = |s, n| {
            files.iter().filter(move |f| {
                f.season == Some(s)
                    && f.number.is_some_and(|start| start <= n)
                    && f.end_number().is_some_and(|last| last >= n)
            })
        };
        let mut here = covers(sn, ep);
        if let Some(item) = here.next() {
            return if here.next().is_none() {
                self.ready(item)
            } else {
                Next::Unknown
            };
        }
        let season = self.seasons.get(&sn);
        if end == 0
            || files
                .iter()
                .any(|f| f.season == Some(sn) && f.number > Some(ep))
            || season.is_some_and(|s| {
                s.planned > end
                    || s.aired > Some(end)
                    || s.active.contains(&Some(ep))
                    || s.rows.last_key_value().is_some_and(|(&n, _)| n > end)
            })
        {
            return Next::Blocked(self.gap(sn, ep));
        }
        let mut premieres = covers(next, 1);
        let premiere = premieres.next();
        let complete = if self.standalone {
            contiguous(files, sn, end)
        } else {
            season.is_some_and(|s| s.planned == end || s.aired == Some(end) && premiere.is_some())
        };
        if !self.totals_available || !self.catalog_read || !complete || premieres.next().is_some() {
            return Next::Unknown;
        }
        if let Some(item) = premiere {
            return self.ready(item);
        }
        if files.iter().any(|f| f.season == Some(next)) {
            return Next::Blocked(self.gap(next, 1));
        }
        if self.standalone {
            return Next::Unknown;
        }
        let following = self.seasons.get(&next).map(|_| {
            let gap = self.gap(next, 1);
            let phase = if gap.phase == "missing" {
                "requestable"
            } else {
                gap.phase
            };
            json!({"seasonNumber":next, "phase":phase, "airDate":gap.air_date})
        });
        let last = self.ended && self.seasons.keys().all(|s| *s <= sn);
        let kind = if last { "series" } else { "season" };
        Next::Finale(json!({
            "kind":kind, "completedSeason":sn,
            "tmdbId":self.title.map(|t| t.tmdb_id), "nextSeason":following
        }))
    }

    fn missing(&self, files: &[LibraryItem], sn: i64) -> Vec<Value> {
        if sn <= 0 {
            return vec![];
        }
        let mut last = self.seasons.get(&sn).map_or(0, |s| {
            s.planned
                .max(s.aired.unwrap_or(0))
                .max(s.rows.keys().next_back().copied().unwrap_or(0))
        });
        let mut present = HashSet::new();
        for file in files {
            if let Some((first, end)) = file.number.zip(file.end_number()) {
                last = last.max(end);
                present.extend(first.max(1)..=end.min(9999));
            }
        }
        (1..=last.min(9999))
            .filter(|n| !present.contains(n))
            .map(|n| {
                let gap = self.gap(sn, n);
                json!({"episodeNumber":n,"name":gap.title,"phase":gap.phase,"airDate":gap.air_date})
            })
            .collect()
    }
}

fn contiguous(files: &[LibraryItem], sn: i64, end: i64) -> bool {
    let mut covered = 0i64;
    for item in files.iter().filter(|f| f.season == Some(sn)) {
        if item.number > Some(covered.saturating_add(1)) {
            break;
        }
        covered = covered.max(item.end_number().unwrap_or(0));
    }
    covered >= end
}

pub(crate) struct Series<'a> {
    pub app: &'a App,
    pub session: &'a Session,
    pub viewer: &'a Viewer,
    pub shelf: &'a Shelf,
    pub desk: &'a Desk,
}

impl Series<'_> {
    fn guide(&self, id: &str) -> Guide {
        let series = self.shelf.by_id(id);
        let mut guide = Guide {
            series: id.to_owned(),
            name: series.map(|s| s.name.clone()).unwrap_or_default(),
            title: series.and_then(|s| s.title).filter(|t| !t.is_movie()),
            standalone: self.app.catalog.is_none()
                && self.app.acquire.is_none()
                && self.app.downloads.shows.is_none(),
            day: today(now(), "UTC"),
            totals_available: self.desk.shows_available(),
            catalog_read: self.app.catalog.is_none(),
            ..Guide::default()
        };
        if let Some(title) = guide.title {
            guide.can_retry = self.session.role != "guest"
                && self
                    .desk
                    .standing(title, self.shelf, None)
                    .as_ref()
                    .is_some_and(can_retry);
            if let Some(show) = self.desk.show(title) {
                for season in &show.seasons {
                    let info = guide.seasons.entry(season.number).or_default();
                    info.aired = Some(season.out.max(season.done));
                    info.planned = season.planned;
                }
                for transfer in &show.transfers {
                    if let Some(sn) = transfer.season
                        && transfer.state != State::Stuck
                    {
                        guide
                            .seasons
                            .entry(sn)
                            .or_default()
                            .active
                            .insert(transfer.episode);
                    }
                }
            }
        }
        guide
    }

    async fn enrich(&self, guide: &mut Guide, sn: i64, detail: Option<&Detail>) {
        let (Some(title), Some(catalog)) = (guide.title, &self.app.catalog) else {
            return;
        };
        // Only explicit totals can prove a finale. A partial list of episode
        // names can prove that another episode exists, never that it is last.
        if let Some(detail) = detail {
            guide.include(detail);
        }
        let budget = Duration::from_millis(750);
        let need_detail = !guide.catalog_read;
        let (detail, rows) = tokio::join!(
            async {
                if !need_detail {
                    return None;
                }
                tokio::time::timeout(budget, catalog.detail_metadata(title))
                    .await
                    .ok()?
                    .ok()
            },
            tokio::time::timeout(budget, catalog.season_episodes(title.tmdb_id, sn))
        );
        if let Some(detail) = detail {
            guide.include(&detail);
        }
        if let Ok(Ok(rows)) = rows {
            let season = guide.seasons.entry(sn).or_default();
            for row in rows {
                season.rows.insert(row.number, row);
            }
        }
    }

    pub async fn missing(&self, id: &str, sn: i64, files: &[LibraryItem]) -> Vec<Value> {
        let mut guide = self.guide(id);
        if sn > 0 {
            self.enrich(&mut guide, sn, None).await;
        }
        guide.missing(files, sn)
    }

    pub async fn play(&self, id: &str, detail: Option<&Detail>) -> Result<Next> {
        let resume = self
            .app
            .begun_episode(self.session, self.viewer, self.shelf.visible_id(id))
            .await
            .ok()
            .flatten();
        self.resolve(id, None, detail, resume.as_deref()).await
    }
    pub async fn next(&self, id: &str, current: Option<&Item>) -> Result<Next> {
        self.resolve(id, current, None, None).await
    }
    async fn resolve(
        &self,
        id: &str,
        current: Option<&Item>,
        detail: Option<&Detail>,
        resume: Option<&str>,
    ) -> Result<Next> {
        let id = self.shelf.visible_id(id);
        require_item_id(id)?;
        let mut files = self
            .shelf
            .episodes(self.app.require_upstream()?, self.viewer, id, None)
            .await?;
        files.retain(|f| f.season > Some(0) && f.number > Some(0));
        let mut guide = self.guide(id);
        let (sn, end) = if let Some(item) = current {
            let (Some(s), Some(n)) = (item.season, item.episode) else {
                return Ok(Next::Unknown);
            };
            if s <= 0 || n <= 0 {
                return Ok(Next::Unknown);
            }
            if guide.name.is_empty() {
                guide.name = item.series_name.clone().unwrap_or_default();
            }
            let end = item.episode_end.filter(|&last| last >= n).unwrap_or(n);
            (i64::from(s), i64::from(end))
        } else {
            let Some(first) = files.first().and_then(|f| f.season) else {
                return Ok(Next::Unknown);
            };
            if let Some(resume) = resume
                && let Some(f) = files.iter().find(|f| f.id == resume)
                && let Some((s, n)) = f.season.zip(f.number)
                && s == first
                && contiguous(&files, s, n)
            {
                return Ok(guide.ready(f));
            }
            let session = self.session.clone();
            let (list, played) = self
                .app
                .db
                .read(move |db| {
                    let mut played = HashSet::new();
                    for f in &files {
                        if place_in(db, &session, &f.id, f.run_time_ticks, f.user_data.as_ref())?
                            .played
                        {
                            played.insert(f.id.clone());
                        }
                    }
                    Ok((files, played))
                })
                .await?;
            files = list;
            let mut position = (first, 0i64);
            for file in &files {
                let (Some(s), Some(n)) = (file.season, file.number) else {
                    continue;
                };
                if !played.contains(&file.id) {
                    break;
                }
                if s != position.0 {
                    if !guide.catalog_read {
                        self.enrich(&mut guide, position.0, detail).await;
                    }
                    if guide.resolve(&files, position.0, position.1).id() != Some(file.id.as_str())
                    {
                        break;
                    }
                } else if n > position.1.saturating_add(1) {
                    break;
                }
                let end = file.end_number().unwrap_or(n);
                position = (
                    s,
                    if s == position.0 {
                        end.max(position.1)
                    } else {
                        end
                    },
                );
            }
            position
        };
        let direct = guide.resolve(&files, sn, end);
        if let Next::Ready(ref ready) = direct
            && ready.season_number == sn
            && direct.id() != current.map(|item| item.id.as_str())
        {
            return Ok(direct);
        }
        self.enrich(&mut guide, sn, detail).await;
        let next = guide.resolve(&files, sn, end);
        if next.id().is_some() && next.id() == current.map(|item| item.id.as_str()) {
            return Ok(Next::Unknown);
        }
        Ok(next)
    }
}
