//! What is in the library, by the number the catalog knows it by, and what one
//! person has seen of it.

use std::{collections::HashMap, sync::Arc};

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
}

#[derive(Default)]
pub struct Shelf {
    items: Vec<ShelfItem>,
    by_title: HashMap<Title, usize>,
    by_id: HashMap<String, usize>,
    pub complete: bool,
}

impl Shelf {
    fn new(library: Vec<LibraryItem>, complete: bool) -> Self {
        let mut shelf = Self {
            complete,
            ..Self::default()
        };
        for item in library {
            let title = item.title();
            let kept = ShelfItem {
                name: item.name.clone().unwrap_or_default(),
                year: item.production_year,
                title,
                seen: item.seen(),
                episodes: item.recursive_item_count.unwrap_or(0),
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
        shelf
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
            return Ok(Arc::new(Shelf::new(Vec::new(), true)));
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
            ("includeItemTypes", "Movie,Series"),
            ("fields", "ProviderIds,RecursiveItemCount"),
            ("enableImages", "false"),
        ];
        let (items, complete) = upstream.library_snapshot(viewer, "Items", &query).await?;
        let shelf = Arc::new(Shelf::new(items, complete));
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
