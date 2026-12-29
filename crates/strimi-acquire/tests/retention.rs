use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::{MetadataExt, symlink},
};
use strimi_acquire::{
    config::RetentionConfig,
    retention::*,
    transfers::*,
    types::{DAY, GIB, MediaType},
};
use tempfile::tempdir;

const NOW: i64 = 100 * DAY;
fn item() -> RetentionItem {
    RetentionItem {
        media_type: MediaType::Tv,
        tmdb_id: 10,
        season_number: 1,
        media_root: "/library".into(),
        files: vec![],
        size_bytes: 10,
        added_at: NOW - 20 * DAY,
        last_played_at: 0,
        started: false,
        finished: false,
        first_season: None,
        series_started: false,
        active_seasons: vec![],
        favorite: false,
        keep_pinned: false,
        playing: false,
        active_intent: false,
    }
}
fn tier(i: RetentionItem) -> Option<u8> {
    rank(&i, NOW, &RetentionConfig::default()).map(|r| r.tier)
}
#[test]
fn grace_and_every_protection() {
    let i = item();
    assert_eq!(tier(i.clone()), Some(3));
    for protected in [
        RetentionItem {
            size_bytes: 0,
            ..i.clone()
        },
        RetentionItem {
            added_at: 0,
            ..i.clone()
        },
        RetentionItem {
            added_at: NOW - DAY,
            ..i.clone()
        },
        RetentionItem {
            favorite: true,
            ..i.clone()
        },
        RetentionItem {
            keep_pinned: true,
            ..i.clone()
        },
        RetentionItem {
            playing: true,
            ..i.clone()
        },
        RetentionItem {
            active_intent: true,
            ..i.clone()
        },
        RetentionItem {
            season_number: 0,
            ..i.clone()
        },
        RetentionItem {
            series_started: true,
            ..i.clone()
        },
        RetentionItem {
            started: true,
            ..i.clone()
        },
        RetentionItem {
            added_at: NOW - 10 * DAY,
            ..i.clone()
        },
        RetentionItem {
            season_number: 2,
            added_at: NOW - 2 * DAY,
            ..i.clone()
        },
        RetentionItem {
            season_number: 2,
            first_season: Some(true),
            added_at: NOW - 3 * DAY,
            ..i.clone()
        },
        RetentionItem {
            season_number: 3,
            active_seasons: vec![4, 2],
            ..i.clone()
        },
        RetentionItem {
            season_number: 2,
            active_seasons: vec![4, 2],
            ..i.clone()
        },
    ] {
        assert_eq!(tier(protected.clone()), None, "{protected:?}")
    }
    let finished = RetentionItem {
        finished: true,
        started: true,
        series_started: true,
        last_played_at: NOW - 7 * DAY,
        ..i
    };
    assert_eq!(tier(finished.clone()), None);
    assert_eq!(
        tier(RetentionItem {
            last_played_at: NOW - 7 * DAY - 1,
            ..finished.clone()
        }),
        Some(1)
    );
    assert_eq!(
        tier(RetentionItem {
            last_played_at: NOW - 8 * DAY,
            active_seasons: vec![1, 2],
            ..finished.clone()
        }),
        None
    );
    assert_eq!(
        tier(RetentionItem {
            media_type: MediaType::Movie,
            last_played_at: NOW - 14 * DAY,
            ..finished
        }),
        None
    );
}
#[test]
fn waterlines_tiers_order_and_stop() {
    let cfg = RetentionConfig::default();
    let i = item();
    let finished = RetentionItem {
        finished: true,
        started: true,
        last_played_at: NOW - 15 * DAY,
        ..i.clone()
    };
    let items = [
        RetentionItem {
            media_type: MediaType::Movie,
            season_number: 0,
            ..finished.clone()
        },
        i.clone(),
        RetentionItem {
            season_number: 2,
            ..i.clone()
        },
        finished,
        RetentionItem {
            tmdb_id: 9,
            size_bytes: 11,
            ..i
        },
    ];
    let plan =
        |free| plan_retention(&items, DiskUsage::new(200, free).unwrap(), NOW, &cfg).unwrap();
    assert!(plan(40).evictions().is_empty());
    assert_eq!(plan(39).bytes_to_free, 21);
    assert_eq!(plan(39).planned_bytes, 31);
    assert_eq!(plan(39).evictions()[2].1.tmdb_id, 9);
    assert_eq!(
        plan(1)
            .evictions()
            .iter()
            .map(|v| v.0.tier)
            .collect::<Vec<_>>(),
        [1, 2, 3, 3, 4]
    );
    assert!(DiskUsage::new(0, 0).is_err());
    assert!(DiskUsage::new(1, 2).is_err());
}
#[test]
fn reserved_blocks_count_as_used() {
    let d = tempdir().unwrap();
    let stat = rustix::fs::statvfs(d.path()).unwrap();
    let usage = disk_usage(d.path()).unwrap();
    assert_eq!(usage.total_bytes, stat.f_frsize * stat.f_blocks);
    assert_eq!(usage.used_bytes, usage.total_bytes - usage.avail_bytes);
    assert!(usage.avail_bytes.abs_diff(stat.f_frsize * stat.f_bavail) < GIB);
    assert_eq!(DiskUsage::new(100, 15).unwrap().used_pct(), 0.85);
}
#[test]
fn preflight_refuses_escape_and_replacement_then_cleans_only_empty_parents() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("media");
    let dir = root.join("Show/Season 01");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("video.mkv");
    let outside = tmp.path().join("other");
    fs::write(&path, "video").unwrap();
    fs::write(&outside, "other").unwrap();
    let plan = |paths: Vec<&std::path::Path>| {
        let i = RetentionItem {
            media_root: root.clone(),
            files: paths
                .into_iter()
                .map(|p| MediaFile::inspect(p).unwrap())
                .collect(),
            ..item()
        };
        plan_retention(
            &[i],
            DiskUsage::new(100, 10).unwrap(),
            NOW,
            &RetentionConfig::default(),
        )
        .unwrap()
    };
    let invalid = plan(vec![&path, &outside]);
    assert!(execute_retention_plan(&invalid, false).is_err());
    assert!(path.exists() && outside.exists());
    symlink(tmp.path(), root.join("escape")).unwrap();
    assert!(execute_retention_plan(&plan(vec![&root.join("escape/other")]), false).is_err());
    let valid = plan(vec![&path]);
    assert!(
        execute_retention_plan(&valid, true)
            .unwrap()
            .deleted
            .is_empty()
    );
    fs::rename(&path, root.join("saved")).unwrap();
    fs::write(&path, "new").unwrap();
    assert!(execute_retention_plan(&valid, false).is_err());
    let allocated = fs::metadata(&path).unwrap().blocks() * 512;
    let deleted = execute_retention_plan(&plan(vec![&path]), false).unwrap();
    assert_eq!(deleted.deleted, vec![path]);
    assert_eq!(deleted.freed_bytes, allocated);
    assert!(!root.join("Show").exists() && root.exists() && outside.exists());
}
#[test]
fn one_viewer_must_have_finished_sixty_percent_of_a_complete_season() {
    let mut show = Show {
        tmdb_id: 42,
        seasons: BTreeMap::from([
            (
                1,
                Season {
                    total: 5,
                    occupied: true,
                    episodes: (1..=5).map(|e| (e, (NOW - 1, true))).collect(),
                },
            ),
            (
                2,
                Season {
                    total: 1,
                    occupied: false,
                    episodes: BTreeMap::from([(1, (NOW, false))]),
                },
            ),
        ]),
    };
    let run = |s: &Show, seen: Vec<u32>, paused, pct, intents: &Intents, meta: BTreeSet<String>| {
        let progress = WatchProgress::from([(
            (42, 1),
            vec![seen.into_iter().collect(), BTreeSet::from([4, 5])],
        )]);
        prefetch_candidates(
            std::slice::from_ref(s),
            &progress,
            paused,
            pct,
            intents,
            &meta,
            NOW,
            &RetentionConfig::default(),
        )
    };
    let none = Intents::default();
    let default = |s: &Show| run(s, vec![1, 2, 3], false, 0.78, &none, BTreeSet::new());
    assert_eq!(default(&show), [(42, 2)]);
    assert!(run(&show, vec![1, 2, 6], false, 0.78, &none, BTreeSet::new()).is_empty());
    for (paused, pct) in [(true, 0.5), (false, 0.781)] {
        assert!(run(&show, vec![1, 2, 3], paused, pct, &none, BTreeSet::new()).is_empty())
    }
    for prefix in ["evicted", "prefetch"] {
        assert!(
            run(
                &show,
                vec![1, 2, 3],
                false,
                0.3,
                &none,
                BTreeSet::from([format!("{prefix}:42:2")])
            )
            .is_empty()
        )
    }
    for intent in [
        Intent::Stopped,
        Intent::Active(BTreeSet::new()),
        Intent::Active(BTreeSet::from([2])),
    ] {
        assert!(
            run(
                &show,
                vec![1, 2, 3],
                false,
                0.3,
                &Intents::from([(42, intent)]),
                BTreeSet::new()
            )
            .is_empty()
        )
    }
    show.seasons.get_mut(&2).unwrap().occupied = true;
    assert!(default(&show).is_empty());
    show.seasons.get_mut(&2).unwrap().occupied = false;
    show.seasons
        .get_mut(&2)
        .unwrap()
        .episodes
        .insert(1, (NOW + 1, false));
    assert!(default(&show).is_empty());
    show.seasons
        .get_mut(&2)
        .unwrap()
        .episodes
        .insert(1, (NOW, true));
    assert!(default(&show).is_empty());
    show.seasons
        .get_mut(&2)
        .unwrap()
        .episodes
        .insert(1, (NOW, false));
    show.seasons.get_mut(&1).unwrap().total = 6;
    assert!(default(&show).is_empty());
}
#[test]
fn priority_and_pause_boundaries() {
    assert_eq!(choose_priority(true, 20 * GIB), Priority::High);
    assert_eq!(choose_priority(false, 4 * GIB), Priority::High);
    assert_eq!(choose_priority(false, 15 * GIB), Priority::Normal);
    assert_eq!(choose_priority(false, 15 * GIB + 1), Priority::Low);
    assert!(!bulk_pack_allowed(150 * GIB - 1, 150));
    assert!(!disk_paused(150 * GIB, 150, false));
    assert!(disk_paused(175 * GIB, 150, true));
    assert!(!disk_paused(175 * GIB + 1, 150, true));
}

#[test]
fn surviving_hardlink_is_never_sacrificed_under_pressure() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("staged");
    let video = dir.path().join("playable.mkv");
    fs::write(&source, vec![7; 65536]).unwrap();
    fs::hard_link(&source, &video).unwrap();
    let plan = || {
        plan_retention(
            &[RetentionItem {
                media_root: dir.path().into(),
                files: vec![MediaFile::inspect(&video).unwrap()],
                size_bytes: 65536,
                ..item()
            }],
            DiskUsage::new(100, 1).unwrap(),
            NOW,
            &RetentionConfig::default(),
        )
        .unwrap()
    };
    assert_eq!(plan().planned_bytes, 0);
    assert!(
        execute_retention_plan(&plan(), false)
            .unwrap()
            .deleted
            .is_empty()
    );
    assert!(video.exists());
    fs::remove_file(source).unwrap();
    let allocated = fs::metadata(&video).unwrap().blocks() * 512;
    assert!(allocated > 0);
    assert_eq!(plan().planned_bytes, allocated);
    assert_eq!(
        execute_retention_plan(&plan(), false).unwrap().freed_bytes,
        allocated
    );
    assert!(!video.exists());
}
