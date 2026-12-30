//! What is in the library, by the number the catalog knows it by, and what one
//! person has seen of it.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use crate::{
    app::App,
    attribution::{Seen, has_started},
    error::Result,
    media::Title,
    upstream::{LibraryItem, Viewer},
};

#[derive(Clone, Debug)]
pub struct ShelfItem {
    pub id: String,
    pub name: String,
    pub year: Option<i64>,
    pub title: Option<Title>,
    pub seen: Seen,
    /// How many episodes of a show are here.
    pub episodes: i64,
    /// Distinct playable and watched coordinates, not the number of files.
    pub seasons: HashMap<i64, (i64, i64)>,
}

#[derive(Default)]
pub struct Shelf {
    items: Vec<ShelfItem>,
    by_title: HashMap<Title, usize>,
    by_id: HashMap<String, usize>,
    pub complete: bool,
}

impl Shelf {
    fn new(library: Vec<LibraryItem>, complete: bool, aliases: HashMap<String, Title>) -> Self {
        let mut shelf = Self {
            complete,
            ..Self::default()
        };
        let mut ranges = HashMap::<String, HashMap<(i64, i64), bool>>::new();
        let mut parents: HashMap<_, _> = library
            .iter()
            .filter(|i| i.kind == "Series")
            .map(|i| {
                (
                    i.id.clone(),
                    i.title()
                        .map(Title::key)
                        .unwrap_or_else(|| format!("item:{}", i.id)),
                )
            })
            .collect();
        parents.extend(aliases.iter().map(|(id, title)| (id.clone(), title.key())));
        for ep in library.iter().filter(|i| i.is_episode()) {
            let Some(id) = ep.series_id.as_ref() else {
                continue;
            };
            let Some(parent) = parents.get(id) else {
                continue;
            };
            let positions = ranges.entry(parent.clone()).or_default();
            if ep.playable_in(id)
                && let (Some(sn), Some(first), Some(last)) = (ep.season, ep.number, ep.end_number())
                && (0..=9999).contains(&sn)
                && first > 0
                && last <= 9999
            {
                for n in first..=last {
                    *positions.entry((sn, n)).or_default() |= ep.seen().played;
                }
            }
        }
        for item in library.into_iter().filter(|i| !i.is_episode()) {
            let mut seasons = HashMap::<i64, (i64, i64)>::new();
            let positions = parents.get(&item.id).and_then(|id| ranges.get(id));
            if let Some(positions) = positions {
                for (&(sn, _), &played) in positions {
                    let counts = seasons.entry(sn).or_default();
                    counts.0 += 1;
                    counts.1 += i64::from(played);
                }
            }
            let title = item.title();
            let kept = ShelfItem {
                name: item.name.clone().unwrap_or_default(),
                year: item.production_year,
                title,
                seen: item.seen(),
                episodes: positions.map_or_else(
                    || item.recursive_item_count.unwrap_or(0),
                    |p| p.len() as i64,
                ),
                seasons,
                id: item.id,
            };
            let at = shelf.items.len();
            shelf.by_id.insert(kept.id.clone(), at);
            if let Some(title) = title {
                // One that is here twice is the copy with the most in it.
                let better = shelf.by_title.get(&title).is_none_or(|other| {
                    let other = &shelf.items[*other];
                    (has_started(kept.seen), kept.episodes)
                        > (has_started(other.seen), other.episodes)
                });
                if better {
                    shelf.by_title.insert(title, at);
                }
            }
            shelf.items.push(kept);
        }
        for (id, title) in aliases {
            if let Some(&at) = shelf.by_title.get(&title) {
                shelf.by_id.entry(id).or_insert(at);
            }
        }
        shelf
    }

    pub fn visible_id<'a>(&'a self, id: &'a str) -> &'a str {
        self.by_id(id).map_or(id, |item| &item.id)
    }

    pub fn playable_in(&self, episode: &LibraryItem, series: &str) -> bool {
        let parent = episode.series_id.as_deref().unwrap_or(series);
        self.visible_id(parent) == self.visible_id(series) && episode.playable_in(parent)
    }

    pub fn find(&self, title: Title) -> Option<&ShelfItem> {
        self.by_title.get(&title).map(|at| &self.items[*at])
    }

    pub fn by_id(&self, item_id: &str) -> Option<&ShelfItem> {
        self.by_id.get(item_id).map(|at| &self.items[*at])
    }

    pub fn items(&self) -> &[ShelfItem] {
        &self.items
    }

    /// Whether there is anything to press play on.
    pub fn is_watchable(&self, title: Title) -> bool {
        self.find(title)
            .is_some_and(|item| title.is_movie() || item.episodes > 0)
    }
}

impl App {
    /// The whole library as one person sees it. Kept for a moment, because a
    /// page of the catalog asks for it again and again.
    pub async fn shelf(&self, viewer: &Viewer, fresh: bool) -> Result<Arc<Shelf>> {
        let Some(upstream) = &self.upstream else {
            return Ok(Arc::new(Shelf {
                complete: true,
                ..Shelf::default()
            }));
        };
        let key = viewer.user_id.clone().unwrap_or_default();
        if !fresh && let Some(shelf) = self.caches.shelves.get(&key) {
            return Ok(shelf);
        }
        let _turn = self.turns.wait(format!("shelf:{key}")).await;
        if !fresh && let Some(shelf) = self.caches.shelves.get(&key) {
            return Ok(shelf);
        }
        let query = [
            ("recursive", "true"),
            ("includeItemTypes", "Movie,Series,Episode"),
            ("fields", "ProviderIds,RecursiveItemCount"),
            ("enableImages", "false"),
        ];
        let (items, complete) = upstream.library_snapshot(viewer, "Items", &query).await?;
        // Resolve only parents referenced by this person's episodes. A global
        // series row must never add a card or an episode to a viewer's shelf.
        let visible: HashSet<_> = items
            .iter()
            .filter(|i| i.kind == "Series")
            .map(|i| &i.id)
            .collect();
        let missing: HashSet<_> = items
            .iter()
            .filter(|i| i.is_episode())
            .filter_map(|i| i.series_id.as_ref())
            .filter(|id| !visible.contains(id))
            .collect();
        let mut aliases = HashMap::new();
        if !missing.is_empty()
            && let Ok(parents) = upstream.series_parents().await
        {
            let verified: HashMap<_, _> = items
                .iter()
                .filter(|i| i.kind == "Series")
                .filter_map(|item| {
                    let title = item.title()?;
                    (parents.get(&item.id) == Some(&title.tmdb_id))
                        .then_some((title.tmdb_id, title))
                })
                .collect();
            for id in missing {
                if let Some(&title) = parents.get(id).and_then(|tmdb| verified.get(tmdb)) {
                    aliases.insert(id.clone(), title);
                }
            }
        }
        let shelf = Arc::new(Shelf::new(items, complete, aliases));
        self.caches.shelves.put(key, Arc::clone(&shelf));
        Ok(shelf)
    }

    /// Titles by their ids in the library, for the few that are needed.
    pub async fn library_items(&self, viewer: &Viewer, ids: &[String]) -> Result<Vec<LibraryItem>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids = ids.join(",");
        let query = [
            ("ids", ids.as_str()),
            ("fields", "ProviderIds,Overview,RecursiveItemCount"),
        ];
        self.require_upstream()?.library(viewer, &query).await
    }
}
