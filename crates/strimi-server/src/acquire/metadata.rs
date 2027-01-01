use crate::{catalog::Catalog, media::Title, remote::Cache};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use strimi_acquire::{
    Error, Result,
    engine::{CatalogueTitle, Metadata},
    importer::{Details, Sidecars},
    scoring::{EpisodeMap, Target, Wanted},
    types::{BoxFuture, MediaType, ProviderIds},
};

#[derive(Clone)]
pub(super) struct ServerMetadata {
    catalog: Option<Catalog>,
    cache: Arc<Cache<Title, CatalogueTitle>>,
}
fn incomplete<T>(_: T) -> Error {
    Error::NotFound("incomplete catalog information".into())
}

type Numbering = BTreeMap<(u32, u32), (u32, u32)>;

/// Only accept an entire display order whose episode identities agree with
/// their native coordinates. TMDB group orders can start at zero or one.
fn display_order(
    data: &serde_json::Value,
    native: &BTreeMap<(u32, u32), Details>,
) -> Option<Numbering> {
    let mut groups = data["groups"].as_array()?.iter().collect::<Vec<_>>();
    groups.sort_by_key(|g| g["order"].as_u64());
    let base = groups.first()?["order"].as_u64()?;
    if base > 1 {
        return None;
    }
    let mut order = Numbering::new();
    let mut seen = std::collections::BTreeSet::new();
    for (index, group) in groups.into_iter().enumerate() {
        if group["order"].as_u64()? != base + index as u64 {
            return None;
        }
        let episodes = group["episodes"].as_array()?;
        if episodes.is_empty() {
            return None;
        }
        for ep in episodes {
            let n = |key: &str| u32::try_from(ep[key].as_u64()?).ok();
            let key = (n("season_number")?, n("episode_number")?);
            let id = ep["id"].as_i64()?;
            let at = n("order")?;
            let label = (index as u32 + 1, at.checked_add(1)?);
            if id <= 0
                || native.get(&key)?.ids.tmdb != Some(id)
                || !seen.insert(id)
                || at as usize >= episodes.len()
                || order.insert(label, key).is_some()
                || (native.contains_key(&label) && label != key)
            {
                return None;
            }
        }
    }
    (order.len() == native.len()).then_some(order)
}

impl ServerMetadata {
    pub fn new(catalog: Option<Catalog>) -> Self {
        Self {
            catalog,
            cache: Arc::new(Cache::new(Duration::from_secs(900), 128)),
        }
    }
    async fn load(&self, kind: MediaType, id: i64) -> Result<CatalogueTitle> {
        let title = Title::parse(kind.as_str(), &id.to_string()).map_err(incomplete)?;
        if let Some(entry) = self.cache.get(&title) {
            return Ok(entry);
        }
        let catalog = self.catalog.as_ref().ok_or_else(|| incomplete(()))?;
        // The direct detail response already includes external_ids and episode_groups.
        let detail = catalog.detail_metadata(title).await.map_err(incomplete)?;
        let ids = ProviderIds {
            tmdb: Some(id),
            tvdb: detail.ids.tvdb,
            imdb: detail.ids.imdb,
        };
        let mut air_times = BTreeMap::new();
        let mut episodes = BTreeMap::new();
        let mut anime_ids = BTreeMap::new();
        let mut runtimes = BTreeMap::new();
        let seconds = |minutes: i64| u32::try_from(minutes).ok()?.checked_mul(60);
        let mut dates = vec![];
        if kind == MediaType::Tv {
            for season in detail.seasons {
                let rows = catalog
                    .season_episodes(id, season.number)
                    .await
                    .map_err(incomplete)?;
                if rows.len() < season.episodes.max(0) as usize {
                    return Err(incomplete(()));
                }
                for episode in rows {
                    let key = (
                        u32::try_from(season.number).map_err(incomplete)?,
                        u32::try_from(episode.number).map_err(incomplete)?,
                    );
                    if let Some(runtime) = episode.runtime.and_then(seconds) {
                        runtimes.insert(key, runtime);
                    }
                    let date = episode.air_date.unwrap_or_default();
                    let mut at = 0;
                    if let Ok(d) = date.parse::<jiff::civil::Date>() {
                        dates.push(((d.year() as u16, d.month() as u8, d.day() as u8), key));
                        at = crate::util::unix_time(&format!("{date}T00:00:00"))
                            .ok_or_else(|| incomplete(()))?
                            .max(1);
                    }
                    if air_times.insert(key, at).is_some() {
                        return Err(incomplete(()));
                    }
                    if let Some(eid) = episode.anidb_episode_id.filter(|v| *v > 0) {
                        anime_ids.insert(key, eid);
                    }
                    episodes.insert(
                        key,
                        Details {
                            title: episode.title,
                            overview: episode.overview.unwrap_or_default(),
                            air_date: date,
                            ids: ProviderIds {
                                tmdb: episode.id,
                                ..Default::default()
                            },
                        },
                    );
                }
            }
        }
        let mut episode_map = EpisodeMap::new(air_times.keys().copied())
            .with_dates(dates)
            .with_episode_runtimes(runtimes);
        if let Some(group) = detail.episode_groups.iter().find(|g| g.kind == 2)
            && let Ok(order) = catalog.absolute_order(group).await
            && order.len() == air_times.len()
        {
            episode_map = episode_map.with_absolute(order);
        }
        let mut alternate = Numbering::new();
        for group in detail.episode_groups.iter().filter(|g| {
            matches!(g.kind, 1 | 3 | 4 | 5 | 6 | 7)
                && g.groups > 1
                && g.episodes == episodes.len() as i64
        }) {
            if let Ok(data) = catalog.episode_group(group).await
                && let Some(order) = display_order(&data, &episodes)
            {
                if order
                    .iter()
                    .any(|(k, v)| alternate.get(k).is_some_and(|old| old != v))
                {
                    alternate.clear();
                    break;
                }
                alternate.extend(order);
            }
        }
        if !alternate.is_empty() {
            episode_map = episode_map.with_alternate(alternate);
        }
        let episode_titles: std::collections::BTreeMap<_, _> = episodes
            .iter()
            .filter(|(_, details)| !details.title.is_empty())
            .map(|(&key, details)| (key, details.title.clone()))
            .collect();
        if !episode_titles.is_empty() {
            episode_map = episode_map.with_episode_titles(episode_titles);
        }
        let is_anime = detail.animated || !anime_ids.is_empty();
        let brief = detail.brief;
        let mut target = Target {
            ids: ids.clone(),
            title: brief.name.clone(),
            aliases: brief.aliases,
            year: brief.year.and_then(|y| y.parse().ok()),
            country: detail.country,
            original_language: detail.language,
            is_anime,
            profile: Default::default(),
            wanted: Wanted::Movie,
            episode_map,
        };
        if let Some(seconds) = detail.runtime.and_then(seconds) {
            target = target.with_runtime_seconds(seconds);
        }
        let details = Sidecars {
            title: Details {
                title: brief.name,
                overview: brief.overview.unwrap_or_default(),
                air_date: brief.released.unwrap_or_default(),
                ids,
            },
            episodes,
        };
        let entry = CatalogueTitle {
            target,
            details,
            air_times,
            anime_ids,
        };
        self.cache.put(title, entry.clone());
        Ok(entry)
    }
}
impl Metadata for ServerMetadata {
    fn lookup(&self, kind: MediaType, id: i64) -> BoxFuture<'_, Result<CatalogueTitle>> {
        Box::pin(self.load(kind, id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn verified_catalog_aliases_pass_the_release_identity_check_but_never_override_ids() {
        use crate::remote::{self, Key, Remote};
        use axum::{Json, Router, http::Uri};
        use strimi_acquire::{
            parser::parse,
            scoring::{RejectReason, matches_target},
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let app = Router::new().fallback(|uri:Uri| async move {
            match uri.path() {
                "/tv/7030" => Json(json!({"id":7030,"name":"HANA-KIMI","first_air_date":"2007-07-03",
                    "original_language":"ja","external_ids":{"tvdb_id":83104},"episode_run_time":[46],
                    "genres":[{"id":18,"name":"Drama"},{"id":35,"name":"Comedy"}],
                    "seasons":[{"season_number":1,"episode_count":2}]})),
                "/tv/7030/season/1" => Json(json!({"episodes":[
                    {"episode_number":1,"runtime":53},{"episode_number":2,"runtime":null}]})),
                "/tv/95557" => Json(json!({"id":95557,"name":"INVINCIBLE","original_language":"en",
                    "genres":[{"id":16,"name":"Animation"}]})),
                "/tv/1429" => {
                    assert!(uri.query().unwrap().contains("alternative_titles"));
                    Json(json!({"id":1429,"name":"Attack on Titan","original_language":"ja",
                        "genres":[{"id":16,"name":"Animation"}],
                        "alternative_titles":{"results":[{"title":"Shingeki no Kyojin"},{"title":"AOT"}]},
                        "seasons":[{"season_number":3,"episode_count":1}]}))
                }
                "/tv/1429/season/3" => Json(json!({"episodes":[{"episode_number":4,"name":"Test","id":4}]})),
                _ => panic!(),
            }
        });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let remote = Remote::new(
            "test",
            &remote::client().unwrap(),
            base.parse().unwrap(),
            Key::None,
        );
        let meta = ServerMetadata::new(Some(Catalog::new(remote, false)));
        let mut target = meta.load(MediaType::Tv, 1429).await.unwrap().target;
        assert!(target.is_anime);
        assert!(
            meta.load(MediaType::Tv, 95557)
                .await
                .unwrap()
                .target
                .is_anime
        );
        let drama = meta.load(MediaType::Tv, 7030).await.unwrap().target;
        assert!(!drama.is_anime);
        assert_eq!(drama.year, Some(2007));
        assert_eq!(drama.ids.tvdb, Some(83104));
        assert_eq!(drama.original_language.as_deref(), Some("ja"));
        assert_eq!(drama.episode_map.runtime_for(&[(1, 1)]), Some(53 * 60));
        assert_eq!(drama.episode_map.runtime_for(&[(1, 2)]), Some(46 * 60));
        assert_eq!(
            drama.episode_map.runtime_for(&[(1, 1), (1, 2)]),
            Some(99 * 60)
        );
        target.wanted = Wanted::Episode((3, 4));
        assert_eq!(target.aliases, ["Shingeki no Kyojin", "AOT"]);
        let release = parse("Shingeki.no.Kyojin.S03E04.1080p.WEB-DL.x264");
        assert!(matches_target(&release, &ProviderIds::default(), &target).is_ok());
        let other = ProviderIds {
            tmdb: Some(999),
            ..Default::default()
        };
        assert_eq!(
            matches_target(&release, &other, &target),
            Err(RejectReason::ConflictingId)
        );
    }

    #[test]
    fn display_order_requires_a_complete_unambiguous_match_by_episode_id() {
        let native = [1, 2, 3]
            .into_iter()
            .map(|ep| {
                (
                    (1, ep),
                    Details {
                        ids: ProviderIds {
                            tmdb: Some(i64::from(ep)),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                )
            })
            .collect();
        let episode = |n, order| json!({"id":n,"season_number":1,"episode_number":n,"order":order});
        let mut split = json!({"groups":[
            {"order":1,"episodes":[episode(3,0)]},
            {"order":0,"episodes":[episode(1,0),episode(2,1)]}
        ]});
        assert_eq!(display_order(&split, &native).unwrap()[&(2, 1)], (1, 3));
        split["groups"][0]["episodes"][0]["id"] = json!(99);
        assert!(display_order(&split, &native).is_none());
        split["groups"][0]["episodes"][0] = episode(2, 0);
        assert!(display_order(&split, &native).is_none());
        split["groups"][1]["episodes"][1] = episode(3, 1);
        assert!(display_order(&split, &native).is_none());
        split["groups"][1]["episodes"] = json!([episode(1, 0)]);
        assert!(display_order(&split, &native).is_none());
    }
}
