// The same relative paths must survive feed ranking, local import and cloud selection.
pub const CASES: &[(&str, Option<&str>, &str, bool)] = &[
    (
        "Extras",
        Some("Pilot"),
        "Extras/Extras.S01E01.1080p.WEB-DL-GRP.mkv",
        true,
    ),
    (
        "Featurette",
        None,
        "Featurette/Featurette.2020.1080p.WEB-DL-GRP.mkv",
        true,
    ),
    (
        "Sample",
        None,
        "Sample/Sample.2020.1080p.WEB-DL-GRP.mkv",
        true,
    ),
    ("Sample", None, "sample.mkv", false),
    ("Featurette", None, "featurette.mkv", false),
    ("Sample", None, "Sample/sample.mkv", false),
    ("Featurette", None, "Featurette/featurette.mkv", false),
    (
        "Extras",
        Some("Pilot"),
        "Extras/Sample/Extras.S01E01.mkv",
        false,
    ),
    ("Extras", Some("Pilot"), "Extras/Extras/clip.mkv", false),
    (
        "Extras",
        Some("Pilot"),
        "Extras/Extras/Extras.S01E01.1080p.mkv",
        false,
    ),
    (
        "Extras",
        Some("Pilot"),
        "Extras/Other.S01E01.1080p.mkv",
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
        "Extras/Show.S01E01.Featurette.1080p.mkv",
        false,
    ),
];
