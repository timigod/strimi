use super::*;
use strimi_acquire::{Error, parser::parse};

pub(super) const DUB: &str = "[Yameii] Hana-Kimi - S01E01 [English Dub] [CR WEB-DL 1080p] [C2EBF1FD] (Hanazakari no Kimitachi e)";
pub(super) const DRAMA: &str = "HANA-KIMI.2007.S01E01.1080p.VIKI.WEB-DL.AAC2.0.H.264-DUSKLiGHT";

fn drama() -> Target {
    Target {
        ids: ProviderIds {
            tvdb: Some(83104),
            ..ProviderIds::tmdb(7030)
        },
        title: "HANA-KIMI".into(),
        year: Some(2007),
        original_language: Some("ja".into()),
        episode_map: EpisodeMap::new([(1, 1)]),
        ..target()
    }
    .with_runtime_seconds(46 * 60)
}

struct Drama;
impl Metadata for Drama {
    fn lookup(&self, kind: MediaType, id: i64) -> BoxFuture<'_, Result<CatalogueTitle>> {
        assert_eq!((kind, id), (MediaType::Tv, 7030));
        Box::pin(async {
            Ok(CatalogueTitle {
                target: drama(),
                details: Sidecars::default(),
                air_times: BTreeMap::from([((1, 1), 1)]),
                anime_ids: BTreeMap::new(),
            })
        })
    }
}

// Retain the fixture's actual tracks and blocks. Set duration and add a
// final cluster timestamp in milliseconds without storing hours of payload.
fn episode(fixture: &[u8], replace: &[u8; 3], minutes: u32) -> Vec<u8> {
    let mut data = fixture.to_vec();
    let index =
        |bytes: &[u8], field: &[u8]| bytes.windows(field.len()).position(|b| b == field).unwrap();
    let at = index(&data, &[b"\x22\xb5\x9c\x83".as_slice(), replace].concat()) + 4;
    if replace != b"eng" {
        data[at..at + 3].copy_from_slice(b"jpn");
    }
    let ticks = minutes * 60_000;
    let at = index(&data, b"\x44\x89\x88") + 3;
    data[at..at + 8].copy_from_slice(&f64::from(ticks).to_be_bytes());
    data.extend(b"\x1f\x43\xb6\x75\x86\xe7\x84");
    data.extend(ticks.to_be_bytes());
    let size = index(&data, b"\x18\x53\x80\x67") + 4;
    let len = (data.len() - size - 8) as u64;
    data[size..size + 8].copy_from_slice(&(len | (1 << 56)).to_be_bytes());
    data
}

#[tokio::test]
async fn hana_kimi_selects_and_imports_the_2007_drama_instead_of_the_cached_dub() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let m = Mock::new(root).await;
    m.cached.store(true, Ordering::SeqCst);
    let mut cfg = m.config(root);
    for (feed, id) in cfg.feeds.iter_mut().zip(["nzbgeek", "prowlarr-9-nyaa-si"]) {
        feed.id = id.into();
        feed.url = format!("{}/{id}", m.base).parse().unwrap();
    }
    let query = TvQuery {
        ids: drama().ids,
        title: drama().title,
        season: Some(1),
        episode: Some(1),
    };
    let found = FeedSet::new(&cfg.feeds, Arc::new(|| 1000))
        .unwrap()
        .search_tv(&query)
        .await;
    assert_eq!(found.releases.len(), 2);
    let dub = found.releases.iter().find(|r| r.title == DUB).unwrap();
    assert_eq!(dub.infohash.as_deref(), Some(HASH));
    assert_eq!(parse(DUB).languages, ["en"]);
    assert_eq!(
        evaluate(dub, &drama()).unwrap_err(),
        RejectReason::WrongTitle
    );
    let ranked = rank_releases(&found.releases, &drama());
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].release.ids.tvdb, Some(83104));
    assert_eq!(ranked[0].release.title, DRAMA);

    let file = root.join("done/job").join(format!("{DUB}.mkv"));
    let refused = |data: Vec<u8>, reason: &str| {
        fs::write(&file, data).unwrap();
        let error = import_completed(
            &cfg.roots,
            &root.join("done"),
            &file,
            &drama(),
            &Sidecars::default(),
        )
        .unwrap_err();
        assert!(
            matches!(error, Error::NotImportable(ref msg) if msg == reason),
            "{error:?}"
        );
        assert!(
            !cfg.roots
                .tv_dir
                .join("HANA-KIMI (2007) [tmdbid-7030]")
                .exists()
        );
    };
    refused(episode(VIDEO, b"eng", 24), "missing target language");
    refused(episode(VIDEO, b"eng", 53), "missing target language");
    let subtitled = include_bytes!("../data/subtitled.mkv");
    refused(episode(subtitled, b"rus", 24), "unexpected runtime");
    fs::remove_file(file).unwrap();

    let mut engine =
        AcquireEngine::new(Connection::open_in_memory().unwrap(), cfg, Drama, m.clone())
            .unwrap()
            .with_worker_wait(IMPORT_WAIT);
    engine.request_tv(7030, &[1], "viewer").await.unwrap();
    let first = engine.tick().await.unwrap();
    assert_eq!(first.submitted, 1, "{first:?}");
    assert_eq!(
        scalar::<String>(
            engine.connection(),
            "SELECT release_title FROM acquire_transfers"
        ),
        DRAMA
    );
    assert_eq!(m.hits("/torrents/createtorrent"), 0);
    assert_eq!(m.hits("/torrents/checkcached"), 0);
    let japanese = episode(subtitled, b"rus", 53);
    fs::write(
        root.join("done/job").join(format!("{DRAMA}.mkv")),
        &japanese,
    )
    .unwrap();
    m.completed.store(true, Ordering::SeqCst);
    let arrival = movie_arrival(&mut engine).await;
    assert_eq!(arrival.imported, 1, "{arrival:?}");
    let path = scalar::<String>(
        engine.connection(),
        "SELECT path FROM acquire_files WHERE tmdb_id=7030",
    );
    assert!(
        path.ends_with("HANA-KIMI (2007) [tmdbid-7030] - S01E01.mkv"),
        "{path}"
    );
    assert_eq!(fs::read(path).unwrap(), japanese);
}

#[test]
fn animated_series_accept_original_and_dual_audio_from_anime_feeds() {
    let show = Target {
        title: "Attack on Titan".into(),
        is_anime: true,
        year: Some(2013),
        ids: ProviderIds::tmdb(1429),
        ..drama()
    }
    .with_runtime_seconds(24 * 60);
    for (label, bytes) in [
        (
            "Dual Audio",
            episode(include_bytes!("../data/dual.mkv"), b"pol", 24),
        ),
        (
            "Japanese",
            episode(include_bytes!("../data/subtitled.mkv"), b"rus", 24),
        ),
    ] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let roots = MediaRoots {
            movies_dir: root.join("movies"),
            tv_dir: root.join("tv"),
            staging_dir: root.join("stage"),
        };
        let name =
            format!("[Group] Attack on Titan - S01E01 [{label}] [CR WEB-DL 1080p] [C2EBF1FD]");
        let item = Release {
            feed_id: "prowlarr-9-nyaa-si".into(),
            feed_priority: 1,
            protocol: FeedProtocol::Torznab,
            title: name.clone(),
            guid: Link::new("anime"),
            link: None,
            magnet: None,
            infohash: Some(HASH.into()),
            size_bytes: Some(GIB),
            published_at: None,
            ids: ProviderIds::default(),
            seeders: Some(10),
            peers: None,
            grabs: None,
            categories: vec![5070],
            language: None,
        };
        let choice = rank_releases(&[item], &show).pop().unwrap();
        let file = root.join(format!("{}.mkv", choice.release.title));
        fs::write(&file, &bytes).unwrap();
        let result = import_completed(&roots, root, &file, &show, &Sidecars::default()).unwrap();
        assert_eq!(result.files[0].episodes, [(1, 1)]);
        assert_eq!(fs::read(&result.files[0].path).unwrap(), bytes);
    }
}

#[test]
fn runtime_accepts_regular_episodes_and_double_length_specials() {
    let fixture = include_bytes!("../data/subtitled.mkv");
    for (usual, actual) in [(22, 22), (42, 42), (46, 53), (42, 84), (22, 44)] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let roots = MediaRoots {
            movies_dir: root.join("movies"),
            tv_dir: root.join("tv"),
            staging_dir: root.join("stage"),
        };
        let file = root.join(format!("{DRAMA}.mkv"));
        fs::write(&file, episode(fixture, b"rus", actual)).unwrap();
        let target = drama().with_runtime_seconds(usual * 60);
        let result = import_completed(&roots, root, &file, &target, &Sidecars::default()).unwrap();
        assert_eq!(result.files[0].episodes, [(1, 1)]);
    }
}

#[path = "clip_paths.rs"]
mod clip_paths;

#[test]
fn catalogue_titles_and_real_clips_rank_and_import_consistently() {
    for (title, episode, name, expected) in [
        (
            "Show",
            Some("Sample Size"),
            "Show.S01E01.Sample.Size.1080p.WEB-DL-GRP.mkv",
            true,
        ),
        (
            "Show",
            Some("Trailer Park"),
            "Show.S01E01.Trailer.Park.1080p.WEB-DL-GRP.mkv",
            true,
        ),
        ("Show", Some("Extras"), "Show.S01E01.Extras.1080p.mkv", true),
        (
            "Sample Show",
            Some("Featurette, The (Part II)"),
            "Sample.Show.S01E01.The.Featurette.1080p.mkv",
            true,
        ),
        (
            "Sample People",
            None,
            "Sample.People.2020.1080p.WEB-DL-GRP.mkv",
            true,
        ),
        (
            "Trailer Park Boys",
            None,
            "Trailer.Park.Boys.2020.1080p.WEB-DL-GRP.mkv",
            true,
        ),
        (
            "Show",
            Some("Sample Size"),
            "Show.S01E01.Sample.Size.1080p.WEB-DL.SAMPLE-GRP.mkv",
            false,
        ),
        (
            "Show",
            Some("Sample Size"),
            "Sample/Show.S01E01.Sample.Size.mkv",
            false,
        ),
        (
            "Show",
            Some("Pilot"),
            "Show.S01E01.Pilot.1080p.SAMPLE.mkv",
            false,
        ),
        (
            "Show",
            Some("Pilot"),
            "Show.S01E01.Pilot.Trailer.1080p.mkv",
            false,
        ),
        ("Show", Some("Pilot"), "sample.mkv", false),
        (
            "Show",
            Some("Trailer Park"),
            "Show.S01E01.Trailer.Park.TRAILER.1080p.mkv",
            false,
        ),
        (
            "Show",
            Some("Trailer Park"),
            "Show.S01E01.Extras.Trailer.Park.1080p.mkv",
            false,
        ),
        (
            "Sample People",
            None,
            "Sample.People.2020.1080p.sample1.mkv",
            false,
        ),
        (
            "Trailer Park Boys",
            None,
            "[Trailer] Trailer.Park.Boys.2020.1080p.mkv",
            false,
        ),
    ]
    .into_iter()
    .chain(clip_paths::CASES.iter().copied())
    {
        let mut wanted = target();
        wanted.title = title.into();
        if let Some(episode) = episode {
            wanted.episode_map = wanted
                .episode_map
                .with_episode_titles([((1, 1), episode.into())]);
        } else {
            wanted.wanted = Wanted::Movie;
        }
        let item = Release {
            feed_id: "one".into(),
            feed_priority: 1,
            protocol: FeedProtocol::Newznab,
            title: name.into(),
            guid: Link::new(name),
            link: None,
            magnet: None,
            infohash: None,
            size_bytes: Some(GIB),
            published_at: None,
            ids: ProviderIds::default(),
            seeders: None,
            peers: None,
            grabs: None,
            categories: vec![],
            language: None,
        };
        let ranked = rank_releases(&[item], &wanted);
        let dir = tempdir().unwrap();
        let root = dir.path();
        let roots = MediaRoots {
            movies_dir: root.join("movies"),
            tv_dir: root.join("tv"),
            staging_dir: root.join("stage"),
        };
        let (job, file) = if let Some((folder, _)) = name.split_once('/') {
            (root.join(folder), root.join(name))
        } else {
            (root.join("job"), root.join("job").join(name))
        };
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, VIDEO).unwrap();
        if expected {
            fs::write(job.join("sample.mkv"), VIDEO).unwrap();
        }
        let result = import_completed(&roots, root, &job, &wanted, &Sidecars::default());
        assert_eq!(
            (ranked.len(), result.is_ok()),
            (usize::from(expected), expected),
            "{name}: {result:?}"
        );
        if expected {
            let result = result.unwrap();
            assert_eq!(result.files.len(), 1);
            assert_eq!(result.files[0].episodes, ranked[0].episodes);
            assert_eq!(fs::read(&result.files[0].path).unwrap(), VIDEO);
        } else {
            assert!(matches!(result, Err(Error::NotImportable(_))));
            assert!(
                matches!(
                    import_completed(&roots, root, &file, &wanted, &Sidecars::default()),
                    Err(Error::NotImportable(_))
                ),
                "{name}"
            );
            assert!(!roots.movies_dir.exists() && !roots.tv_dir.exists());
        }
    }
}

#[test]
fn trailing_id_keeps_import_dependent_on_the_actual_audio() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let roots = MediaRoots {
        movies_dir: root.join("movies"),
        tv_dir: root.join("tv"),
        staging_dir: root.join("stage"),
    };
    let mut wanted = target();
    wanted.original_language = Some("ja".into());
    wanted.episode_map = wanted
        .episode_map
        .with_episode_titles([((1, 1), "Pilot".into())]);
    let file = root.join("River.2020.S01E01.Pilot.1080p.WEB-DL-GER [tvdb-13].mkv");
    let import = || import_completed(&roots, root, &file, &wanted, &Sidecars::default());
    fs::write(&file, VIDEO).unwrap();
    assert!(
        matches!(import(), Err(Error::NotImportable(reason)) if reason == "missing target language")
    );
    let japanese = episode(include_bytes!("../data/subtitled.mkv"), b"rus", 24);
    fs::write(&file, &japanese).unwrap();
    let imported = import().unwrap();
    assert_eq!(imported.files.len(), 1);
    assert_eq!(imported.files[0].episodes, [(1, 1)]);
    assert_eq!(fs::read(&imported.files[0].path).unwrap(), japanese);
}

#[path = "release_cases.rs"]
mod release_cases;

struct SingleEpisode(Target);
impl Metadata for SingleEpisode {
    fn lookup(&self, _: MediaType, _: i64) -> BoxFuture<'_, Result<CatalogueTitle>> {
        Box::pin(async {
            Ok(CatalogueTitle {
                target: self.0.clone(),
                details: Sidecars::default(),
                air_times: BTreeMap::from([((1, 1), 1)]),
                anime_ids: BTreeMap::new(),
            })
        })
    }
}

#[tokio::test]
async fn worker_ranking_and_import_agree_on_catalogue_and_track_evidence() {
    let japanese = episode(include_bytes!("../data/subtitled.mkv"), b"rus", 24);
    let service = tempdir().unwrap();
    let mock = Mock::new(service.path()).await;
    for case in release_cases::cases() {
        let mut wanted = target();
        wanted.episode_map =
            EpisodeMap::new([(1, 1)]).with_episode_titles([((1, 1), case.episode.into())]);
        wanted.is_anime = case.anime;
        wanted.original_language = Some("ja".into());
        let name = case.name;
        let dir = tempdir().unwrap();
        let root = dir.path();
        let mut cfg = mock.config(root);
        cfg.feeds.truncate(1);
        cfg.feeds[0].url = format!("{}/witness", mock.base).parse().unwrap();
        *mock.release.lock().unwrap() = name.clone();
        let feed = FeedSet::new(&cfg.feeds, Arc::new(|| 1000)).unwrap();
        let found = feed
            .search_tv(&TvQuery {
                ids: wanted.ids.clone(),
                title: wanted.title.clone(),
                season: Some(1),
                episode: Some(1),
            })
            .await;
        assert_eq!(found.releases.len(), 1, "{name}");
        let ranked = rank_releases(&found.releases, &wanted);
        assert_eq!(
            ranked.len(),
            usize::from(case.accepted),
            "{name} anime={} tracks={:?}",
            case.anime,
            case.languages
        );

        let mut engine = AcquireEngine::new(
            Connection::open_in_memory().unwrap(),
            cfg.clone(),
            SingleEpisode(wanted.clone()),
            mock.clone(),
        )
        .unwrap();
        engine.request_tv(10, &[1], "viewer").await.unwrap();
        let before = mock.hits("mode=addurl");
        let report = engine.tick().await.unwrap();
        assert!(report.errors.is_empty(), "{name}: {report:?}");
        assert_eq!(
            report.submitted,
            usize::from(case.accepted),
            "{name}: {report:?}"
        );
        assert_eq!(
            mock.hits("mode=addurl") - before,
            usize::from(case.accepted),
            "{name}"
        );

        let done = root.join("done");
        let file = done.join(if name.ends_with(".mkv") {
            name.clone()
        } else {
            format!("job/{name}.mkv")
        });
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, &japanese).unwrap();
        let result = import_completed(&cfg.roots, &done, &file, &wanted, &Sidecars::default());
        assert_eq!(result.is_ok(), case.accepted, "{name}: {result:?}");
        if let Ok(imported) = result {
            assert_eq!(imported.files[0].episodes, ranked[0].episodes);
            assert_eq!(fs::read(&imported.files[0].path).unwrap(), japanese);
        } else {
            assert!(matches!(result, Err(Error::NotImportable(_))));
        }
    }
}
