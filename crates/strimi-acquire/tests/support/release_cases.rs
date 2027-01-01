// Shared feed, worker, import and cloud witnesses. Even refused files have
// valid Japanese tracks so a container failure cannot satisfy a name check.
pub struct Case {
    pub episode: &'static str,
    pub name: String,
    pub anime: bool,
    pub accepted: bool,
    pub languages: &'static [&'static str],
}

pub fn cases() -> Vec<Case> {
    let mut cases = vec![];
    for anime in [false, true] {
        let mut add = |episode, text: String, accepted, languages: &'static [&'static str]| {
            cases.push(Case {
                episode,
                name: format!("River.2020.S01E01.{text}.1080p.WEB-DL-GRP"),
                anime,
                accepted,
                languages,
            });
        };
        for id in [
            "{tvdb-13}",
            "[tvdb-13]",
            "(tvdb-13)",
            "tvdb-13",
            "tmdb-10",
            "[imdb-tt0000011]",
            "imdb-tt0000011",
        ] {
            for title in [
                "Sample Size",
                "Trailer Park",
                "Extras",
                "Pilot",
                "Special Delivery",
                "The Last Movie",
                "The French Connection",
            ] {
                let tag = format!("{id}.{}", title.replace(' ', "."));
                add(title, tag.clone(), true, &[]);
                if matches!(title, "Sample Size" | "Trailer Park" | "Extras") {
                    add(title, format!("{tag}.SAMPLE"), false, &[]);
                }
            }
            add(
                "Japanese Dreams",
                format!("{id}.Japanese.Dreams.[ENG][DUB]"),
                false,
                &["en"],
            );
        }
        add(
            "The French Connection",
            "The.{tmdb-10}.French.tvdb-13.Connection".into(),
            true,
            &[],
        );
        add(
            "Sample Size",
            "WEB-DL.tvdb-13.Sample.Size".into(),
            true,
            &[],
        );
        add("Pilot", "[DUB][ENG].Pilot".into(), false, &["en"]);
        add("Pilot", "Pilot.[ENG][DUB]".into(), false, &["en"]);
        for language in ["ENG", "[ENG]", "(ENG)", "{ENG}"] {
            for dub in ["DUB", "[DUB]", "(DUBBED)", "{DUB}"] {
                for pair in [format!("{dub} {language}"), format!("{language} {dub}")] {
                    add("Pilot", format!("Pilot.{pair}"), false, &["en"]);
                    add("Pilot", format!("{pair}.Pilot"), false, &["en"]);
                }
            }
        }
        for subs in [
            "SUB",
            "SUBS",
            "Multi-Subs",
            "Multi Subs",
            "Multiple Subtitles",
            "MULTISUBS",
        ] {
            add(
                "Pilot",
                format!("Pilot.[English Dub][{subs}]"),
                false,
                &["en"],
            );
            add(
                "Pilot",
                format!("Pilot.[German Dub][{subs}]"),
                false,
                &["de"],
            );
        }
        add("Pilot", "Pilot.Japanese".into(), true, &["ja"]);
        add("Pilot", "Pilot.Dual.Audio".into(), true, &[]);
        add(
            "Pilot",
            "Pilot.[ENG][DUB].[Japanese Subs]".into(),
            false,
            &["en"],
        );
        for dir in ["Sample", "Trailers", "Extras", "Featurettes"] {
            cases.push(Case {
                episode: "Sample Size",
                name: format!(
                    "job/{dir}/River.2020.S01E01.tvdb-13.Sample.Size.1080p.WEB-DL-GRP.mkv"
                ),
                anime,
                accepted: false,
                languages: &[],
            });
        }
    }
    cases.push(Case {
        episode: "Pilot",
        name: "[Erai-raws] River.2020.S01E01.Pilot.1080p.WEB-DL.[ENG][FRE]".into(),
        anime: true,
        accepted: true,
        languages: &[],
    });
    cases
}
