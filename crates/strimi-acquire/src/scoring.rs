//! Decides whether a release is the title that was asked for, and how good it is.
//!
//! The first question is a fence. It is better to find nothing than to file the
//! wrong show under the right name.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    config::FeedProtocol,
    feeds::Release,
    languages::language,
    parser::{
        Codec, EpisodeSpec, Hdr, ParsedRelease, Resolution, Source, parse_for_target, title_key,
        title_words,
    },
    types::{EpisodeKey, GIB, MIB, ProviderIds},
};

/// The points of a release that is never taken.
pub const REJECTED: i32 = -10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QualityProfile {
    /// For a show so long that 4K would fill the disk.
    Tv1080p,
    #[default]
    Uhd4kOr1080p,
}

impl QualityProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tv1080p => "1080p-tv",
            Self::Uhd4kOr1080p => "4k-or-1080p",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeasonSize {
    pub number: u32,
    pub episodes: u32,
}

/// Five regular seasons or sixty regular episodes. Specials do not count.
pub fn is_long_tv_series(seasons: &[SeasonSize]) -> bool {
    let regular = || seasons.iter().filter(|season| season.number > 0);
    regular().count() >= 5
        || regular()
            .map(|season| u64::from(season.episodes))
            .sum::<u64>()
            >= 60
}

pub fn quality_profile(seasons: &[SeasonSize]) -> QualityProfile {
    if is_long_tv_series(seasons) {
        QualityProfile::Tv1080p
    } else {
        QualityProfile::Uhd4kOr1080p
    }
}

/// Translates other ways of numbering a show into the catalogue's own.
///
/// Only numbers that are written down here are ever translated. A bare number
/// that is not in the map could be any episode, so it is refused.
#[derive(Debug, Clone, Default)]
pub struct EpisodeMap {
    // Catalogue hints travel with the mapping when a search narrows the target.
    pub(crate) runtime_seconds: Option<u32>,
    runtimes: BTreeMap<EpisodeKey, u32>,
    pub(crate) silent: bool,
    native: BTreeSet<EpisodeKey>,
    absolute: BTreeMap<u32, EpisodeKey>,
    /// Seasons as another catalogue splits them, such as TVDB or an episode group.
    alternate: BTreeMap<EpisodeKey, EpisodeKey>,
    dates: BTreeMap<(u16, u8, u8), Option<EpisodeKey>>,
    titles: BTreeMap<EpisodeKey, String>,
}

impl EpisodeMap {
    /// Every regular episode. When no number is missing they can also be
    /// counted from the start of the show.
    pub fn new(episodes: impl IntoIterator<Item = EpisodeKey>) -> Self {
        let native: BTreeSet<_> = episodes
            .into_iter()
            .filter(|(season, episode)| *season > 0 && *episode > 0)
            .collect();
        let mut before = (0, 0);
        let without_gaps = native.iter().all(|&(season, episode)| {
            let follows = (season == before.0 && episode == before.1 + 1)
                || (season == before.0 + 1 && episode == 1);
            before = (season, episode);
            follows
        });
        let absolute = if without_gaps {
            (1..).zip(native.iter().copied()).collect()
        } else {
            BTreeMap::new()
        };
        Self {
            native,
            absolute,
            ..Self::default()
        }
    }

    /// Numbers that a catalogue gives itself. They replace the counted ones.
    pub fn with_absolute(mut self, numbers: impl IntoIterator<Item = (u32, EpisodeKey)>) -> Self {
        let mut mapped = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for (n, key) in numbers {
            if n == 0
                || key.0 == 0
                || key.1 == 0
                || !seen.insert(key)
                || (!self.native.is_empty() && !self.native.contains(&key))
                || mapped.insert(n, key).is_some()
            {
                self.absolute.clear();
                return self;
            }
        }
        if !mapped.is_empty() {
            self.absolute = mapped;
        }
        self
    }

    /// Pairs of the other numbering and the catalogue's own.
    pub fn with_alternate(
        mut self,
        pairs: impl IntoIterator<Item = (EpisodeKey, EpisodeKey)>,
    ) -> Self {
        let mut alternate = BTreeMap::new();
        for (key, native) in pairs {
            if key.0 == 0
                || key.1 == 0
                || (!self.native.is_empty() && !self.native.contains(&native))
                || alternate.insert(key, native).is_some_and(|v| v != native)
            {
                self.alternate.clear();
                return self;
            }
        }
        self.alternate = alternate;
        self
    }

    pub fn with_episode_runtimes(mut self, seconds: BTreeMap<EpisodeKey, u32>) -> Self {
        self.runtimes = seconds;
        self
    }

    /// Sum the actual mapped episodes. Only use the series length for gaps.
    pub fn runtime_for(&self, keys: &[EpisodeKey]) -> Option<u32> {
        if keys.is_empty() {
            return self.runtime_seconds;
        }
        keys.iter().try_fold(0u32, |sum, key| {
            sum.checked_add(self.runtimes.get(key).copied().or(self.runtime_seconds)?)
        })
    }

    /// Canonical episode titles from the catalogue so episode prose is never read as release tags.
    pub fn with_episode_titles(
        mut self,
        titles: impl IntoIterator<Item = (EpisodeKey, String)>,
    ) -> Self {
        self.titles = titles
            .into_iter()
            .filter(|(_, title)| !title.trim().is_empty())
            .collect();
        self
    }

    pub fn episode_title(&self, key: EpisodeKey) -> Option<&str> {
        self.titles.get(&key).map(String::as_str)
    }

    /// Two episodes on one day cannot be told apart by that day.
    pub fn with_dates(
        mut self,
        dates: impl IntoIterator<Item = ((u16, u8, u8), EpisodeKey)>,
    ) -> Self {
        for (date, episode) in dates {
            self.dates
                .entry(date)
                .and_modify(|known| *known = None)
                .or_insert(Some(episode));
        }
        self
    }

    pub fn absolute(&self, number: u32) -> Option<EpisodeKey> {
        self.absolute.get(&number).copied()
    }

    pub fn absolute_number(&self, episode: EpisodeKey) -> Option<u32> {
        self.absolute
            .iter()
            .find(|(_, known)| **known == episode)
            .map(|(number, _)| *number)
    }

    /// `None` when the two numberings give one number to different episodes.
    pub fn numbered(&self, episode: EpisodeKey) -> Option<EpisodeKey> {
        let other = self.alternate.get(&episode).copied();
        if self.native.is_empty() {
            return other.or(Some(episode));
        }
        match (self.native.contains(&episode), other) {
            (true, Some(other)) if other != episode => None,
            (true, _) => Some(episode),
            (false, other) => other,
        }
    }

    fn season(&self, season: u32) -> Option<Vec<EpisodeKey>> {
        let within = |key: &&EpisodeKey| key.0 == season;
        let native: Vec<_> = self.native.iter().filter(within).copied().collect();
        let other: Vec<_> = self
            .alternate
            .iter()
            .filter(|(key, _)| key.0 == season)
            .map(|(_, episode)| *episode)
            .collect();
        match (native.is_empty(), other.is_empty()) {
            (true, true) => None,
            (true, false) => Some(other),
            (false, true) => Some(native),
            // Both know this season. They have to agree about what is in it.
            (false, false) => (other == native).then_some(native),
        }
    }

    /// Which episodes a release holds, or why that cannot be known.
    pub fn resolve(&self, spec: &EpisodeSpec) -> Result<Vec<EpisodeKey>, RejectReason> {
        let unmapped = RejectReason::UnmappedEpisode;
        match spec {
            EpisodeSpec::Movie => Err(RejectReason::NotAnEpisode),
            EpisodeSpec::MultiSeason { .. } => Err(RejectReason::SeveralSeasons),
            EpisodeSpec::SingleEpisode { season, episode } => self
                .numbered((*season, *episode))
                .map(|key| vec![key])
                .ok_or(unmapped),
            EpisodeSpec::MultiEpisode { season, episodes } => episodes
                .iter()
                .map(|episode| self.numbered((*season, *episode)))
                .collect::<Option<_>>()
                .ok_or(unmapped),
            EpisodeSpec::SeasonPack { season } => self.season(*season).ok_or(unmapped),
            EpisodeSpec::AbsoluteEpisode(number) => {
                self.absolute(*number).map(|key| vec![key]).ok_or(unmapped)
            }
            EpisodeSpec::AbsolutePack(first, last) => (*first..=*last)
                .map(|number| self.absolute(number))
                .collect::<Option<_>>()
                .ok_or(unmapped),
            EpisodeSpec::Daily { year, month, day } => self
                .dates
                .get(&(*year, *month, *day))
                .copied()
                .flatten()
                .map(|key| vec![key])
                .ok_or(unmapped),
        }
    }
}

/// What to look for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    Movie,
    Episode(EpisodeKey),
    /// The episodes of this season that are still missing.
    Season {
        season: u32,
        episodes: Vec<u32>,
    },
}

#[derive(Debug, Clone)]
pub struct Target {
    pub ids: ProviderIds,
    pub title: String,
    pub aliases: Vec<String>,
    /// Of the film, or of the first season.
    pub year: Option<u16>,
    /// Two letters, such as `US`. It settles `The.Office.US`.
    pub country: Option<String>,
    pub original_language: Option<String>,
    pub is_anime: bool,
    pub profile: QualityProfile,
    pub wanted: Wanted,
    pub episode_map: EpisodeMap,
}

impl Target {
    pub(crate) fn codes_are_subtitles(&self) -> bool {
        self.is_anime && self.original_language.as_deref().is_some_and(|l| l != "en")
    }

    pub(crate) fn matches_title(&self, parsed: &ParsedRelease) -> bool {
        matches!(
            compare_titles(parsed, self, self.wanted == Wanted::Movie),
            TitleMatch::Same | TitleMatch::Country(_)
        )
    }

    pub(crate) fn episode_title_for(&self, spec: &EpisodeSpec) -> Option<&str> {
        if self.wanted == Wanted::Movie || self.episode_map.titles.is_empty() {
            return None;
        }
        if !matches!(
            spec,
            EpisodeSpec::SingleEpisode { .. }
                | EpisodeSpec::AbsoluteEpisode(_)
                | EpisodeSpec::Daily { .. }
        ) {
            return None;
        }
        let keys = self.episode_map.resolve(spec).ok()?;
        self.episode_map.episode_title(*keys.first()?)
    }

    /// Expected duration of a film or one episode. Zero means unknown.
    pub fn with_runtime_seconds(mut self, seconds: u32) -> Self {
        self.episode_map.runtime_seconds = (seconds > 0).then_some(seconds);
        self
    }

    /// Only the catalogue can opt a known silent work out of audio checks.
    pub fn with_silent(mut self, silent: bool) -> Self {
        self.episode_map.silent = silent;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum RejectReason {
    #[error("it carries the id of another title")]
    ConflictingId,
    #[error("it advertises a dub without the original audio")]
    WrongAudio,
    #[error("it has another title")]
    WrongTitle,
    #[error("it is from another year")]
    WrongYear,
    #[error("it does not say which year")]
    MissingYear,
    #[error("it holds other episodes")]
    WrongEpisode,
    #[error("its number is not known to be one of the episodes")]
    UnmappedEpisode,
    #[error("it names no episode")]
    NotAnEpisode,
    #[error("it names an episode, and a film was wanted")]
    NotAMovie,
    #[error("it holds several seasons")]
    SeveralSeasons,
    #[error("it is a sample")]
    Sample,
    #[error("it is AV1, which many players cannot show")]
    UnsupportedCodec,
    #[error("it was filmed in a cinema")]
    LowQuality,
    #[error("it is larger than the profile allows")]
    AboveProfile,
    #[error("nobody shares it")]
    NoSeeders,
    #[error("it has no subtitles anybody here can read")]
    UnsubbedRaw,
    #[error("it is not a video")]
    NotVideo,
    #[error("it is too small to be real")]
    TooSmall,
    #[error("it is too large")]
    TooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityMatch {
    /// Empty for a film.
    pub episodes: Vec<EpisodeKey>,
    /// An id agreed, not only the title.
    pub by_id: bool,
}

#[derive(Debug, PartialEq)]
enum TitleMatch {
    Same,
    /// The same with a country after it.
    Country(String),
    /// One title starts with the other. These are almost always two works.
    Longer,
    Different,
}

const COUNTRIES: &[&str] = &["us", "uk", "au", "nz", "ca", "ie"];
const EDITIONS: &[&str] = &[
    "extended",
    "unrated",
    "uncut",
    "remastered",
    "theatrical",
    "imax",
    "proper",
    "repack",
];

fn compare_titles(parsed: &ParsedRelease, target: &Target, is_movie: bool) -> TitleMatch {
    let mut found = parsed.title_tokens.as_slice();
    while let [rest @ .., last] = found
        && !rest.is_empty()
        && EDITIONS.contains(&last.as_str())
    {
        found = rest;
    }
    let found_key = title_key(found);
    // `Space.1999.S01E01` and `Open.Season.3.2010` both hide part of the title.
    let with_year = parsed
        .year
        .filter(|_| !parsed.year_follows_episode)
        .map(|year| format!("{found_key}{year}"));
    let whole = is_movie.then(|| title_key(&parsed.words_before_year));
    let known: Vec<_> = std::iter::once(&target.title)
        .chain(&target.aliases)
        .map(|title| title_words(title))
        .filter(|words| !words.is_empty())
        .collect();
    let same = |words: &Vec<String>| {
        let key = title_key(words);
        key == found_key || Some(&key) == with_year.as_ref() || Some(&key) == whole.as_ref()
    };
    if known.iter().any(same) {
        return TitleMatch::Same;
    }
    if let [rest @ .., country] = found
        && COUNTRIES.contains(&country.as_str())
        && known
            .iter()
            .any(|words| title_key(words) == title_key(rest))
    {
        return TitleMatch::Country(country.clone());
    }
    let overlaps = |words: &Vec<String>| {
        let shorter = words.len().min(found.len());
        shorter > 0 && words[..shorter] == found[..shorter]
    };
    if known.iter().any(overlaps) {
        return TitleMatch::Longer;
    }
    TitleMatch::Different
}

/// The fence. `ids` are the ones the feed gave.
pub fn matches_target(
    parsed: &ParsedRelease,
    ids: &ProviderIds,
    target: &Target,
) -> Result<IdentityMatch, RejectReason> {
    if parsed.conflicting_ids
        || ids.conflicts_with(&parsed.ids)
        || target.ids.conflicts_with(ids)
        || target.ids.conflicts_with(&parsed.ids)
    {
        return Err(RejectReason::ConflictingId);
    }
    // Feed attributes may echo the query. Keep them separate from IDs
    // embedded in the release. Neither overrides contrary format or year.
    let feed_match = target.ids.agrees_with(ids);
    let embedded_match = target.ids.agrees_with(&parsed.ids);
    let by_id = feed_match || embedded_match;
    let is_movie = target.wanted == Wanted::Movie;
    let accepted = match compare_titles(parsed, target, is_movie) {
        TitleMatch::Same => true,
        TitleMatch::Country(country) => {
            by_id
                || target.country.as_deref().is_some_and(|known| {
                    let known = known.to_ascii_lowercase();
                    known == country || (known == "gb" && country == "uk")
                })
        }
        // Some feeds echo the id from the query even for unrelated results.
        TitleMatch::Longer | TitleMatch::Different => false,
    };
    if !accepted {
        return Err(RejectReason::WrongTitle);
    }
    if is_movie {
        movie_matches(parsed, target, by_id)?;
        return Ok(IdentityMatch {
            episodes: Vec::new(),
            by_id,
        });
    }
    if show_year_contradicts(parsed, target) {
        return Err(RejectReason::WrongYear);
    }
    let episodes = target.episode_map.resolve(&parsed.episode_spec)?;
    let fits = match &target.wanted {
        Wanted::Movie => false,
        Wanted::Episode(wanted) => {
            let is_pack = matches!(
                parsed.episode_spec,
                EpisodeSpec::SeasonPack { .. } | EpisodeSpec::AbsolutePack(..)
            );
            !is_pack && episodes.contains(wanted) && episodes.len() <= 4
        }
        Wanted::Season {
            season,
            episodes: wanted,
        } => {
            episodes.iter().all(|key| key.0 == *season)
                && wanted
                    .iter()
                    .all(|number| episodes.contains(&(*season, *number)))
        }
    };
    if !fits {
        return Err(RejectReason::WrongEpisode);
    }
    Ok(IdentityMatch { episodes, by_id })
}

fn movie_matches(parsed: &ParsedRelease, target: &Target, by_id: bool) -> Result<(), RejectReason> {
    // A number at the end of a film's name looks like an episode.
    let whole = title_key(&parsed.words_before_year);
    let is_whole_title = std::iter::once(&target.title)
        .chain(&target.aliases)
        .any(|title| title_key(&title_words(title)) == whole);
    if parsed.explicit_episode || (parsed.episode_spec != EpisodeSpec::Movie && !is_whole_title) {
        return Err(RejectReason::NotAMovie);
    }
    let Some(known) = target.year else {
        return Ok(());
    };
    // `Blade.Runner.2049` has a number that is no year of release.
    let is_in_title = parsed.year.is_some_and(|year| {
        title_words(&target.title).contains(&year.to_string())
            && !parsed.title_tokens.contains(&year.to_string())
            && year.abs_diff(known) > 1
    });
    match parsed.year.filter(|_| !is_in_title) {
        None if by_id => Ok(()),
        None => Err(RejectReason::MissingYear),
        Some(year) if year.abs_diff(known) > 1 => Err(RejectReason::WrongYear),
        Some(_) => Ok(()),
    }
}

/// In front of the episode the year tells two shows of one name apart. Behind
/// it, it can be the year of a later season.
fn show_year_contradicts(parsed: &ParsedRelease, target: &Target) -> bool {
    let (Some(year), Some(first)) = (parsed.year, target.year) else {
        return false;
    };
    if title_words(&target.title).contains(&year.to_string()) {
        return false;
    }
    let is_first_season = matches!(
        parsed.episode_spec,
        EpisodeSpec::SingleEpisode { season: 1, .. }
            | EpisodeSpec::MultiEpisode { season: 1, .. }
            | EpisodeSpec::SeasonPack { season: 1 }
    );
    let too_late =
        year > first.saturating_add(1) && (is_first_season || !parsed.year_follows_episode);
    year.saturating_add(1) < first || too_late
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Score {
    pub points: i32,
    pub rejected: Option<RejectReason>,
}

impl Score {
    fn reject(reason: RejectReason) -> Self {
        Self {
            points: REJECTED,
            rejected: Some(reason),
        }
    }

    /// A release only in the wrong language ends up below zero.
    pub fn is_acceptable(&self) -> bool {
        self.rejected.is_none() && self.points > 0
    }
}

/// How good a release is, once it is known to be the right one.
pub fn score_release(
    release: &Release,
    parsed: &ParsedRelease,
    target: &Target,
    episodes: usize,
) -> Score {
    if let Some(reason) = refuse(release, parsed, target, episodes) {
        return Score::reject(reason);
    }
    let resolution = match parsed.resolution {
        Resolution::Uhd2160 => 400,
        Resolution::Hd1080 => 300,
        Resolution::Hd720 => 100,
        Resolution::Unknown => 20,
        Resolution::Sd480 => 0,
    };
    let source = match parsed.source {
        Source::Bluray => 100,
        Source::WebDl => 90,
        Source::WebRip => 60,
        Source::Remux => 40,
        Source::Hdtv => 20,
        Source::Unknown | Source::Cam => 0,
    };
    let codec = match parsed.codec {
        Codec::Hevc | Codec::Avc => 20,
        Codec::Av1 | Codec::Other => 0,
    };
    let hdr = match parsed.hdr {
        Hdr::Hdr10 => 20,
        Hdr::DolbyVision => 10,
        Hdr::None => 0,
    };
    let protocol = match release.protocol {
        FeedProtocol::Newznab => 150,
        FeedProtocol::Torznab => 0,
    };
    let seeders = release.seeders.unwrap_or_default().min(20).cast_signed();
    let priority = release.feed_priority.min(50).cast_signed();
    let points = resolution + source + codec + hdr + protocol + seeders - priority
        + language_points(release, parsed, target);
    Score {
        points,
        rejected: None,
    }
}

fn same_language(tag: &str, original: &str) -> bool {
    tag == original || language(tag).is_some_and(|code| Some(code) == language(original))
}

fn language_points(release: &Release, parsed: &ParsedRelease, target: &Target) -> i32 {
    let original = target.original_language.as_deref();
    let wanted = |lang: &str| same_language(lang, original.unwrap_or("en"));
    if parsed.languages.is_empty() && parsed.possible_dub.is_some_and(|lang| !wanted(lang)) {
        return -1000;
    }
    let title_foreign_only =
        !parsed.languages.is_empty() && !parsed.languages.iter().any(|lang| wanted(lang));
    let first = parsed
        .languages
        .iter()
        .copied()
        .find(|lang| wanted(lang))
        .or_else(|| parsed.languages.first().copied())
        .or(release.language.as_deref());
    // Reward dual audio only when the listed tracks can include the original.
    let is_anime_dual = parsed.is_dual_audio
        && target.is_anime
        && (parsed.languages.is_empty() || !title_foreign_only)
        && first.is_none_or(|first| first == "en" || wanted(first));
    if is_anime_dual {
        return 150;
    }
    // Explicitly named foreign tracks cannot imply another, unlisted track.
    let foreign_last_resort = parsed.is_dual_audio
        && (!title_foreign_only
            || (parsed.languages.len() == 1 && original.unwrap_or("en") == "en"));
    match first {
        // Nothing is said, so it is most likely the original.
        None if original == Some("en") => 200,
        None => 100,
        Some(first) if wanted(first) => 200,
        // English on the feed can describe subtitles. Check the tracks at import.
        Some("en") if parsed.languages.is_empty() => 100,
        Some(_) if foreign_last_resort => -500,
        Some(_) => -1000,
    }
}

/// Name evidence is identical for a feed, a completed file and a cloud manifest.
/// Import still verifies actual tracks, even when the name says nothing.
pub(crate) fn name_refusal(parsed: &ParsedRelease, target: &Target) -> Option<RejectReason> {
    if let Some(original) = target.original_language.as_deref()
        && original != "en"
        && !parsed.languages.is_empty()
        && !parsed
            .languages
            .iter()
            .any(|tag| same_language(tag, original))
        && (!parsed.is_dual_audio || parsed.languages.len() > 1)
    {
        return Some(RejectReason::WrongAudio);
    }
    if parsed.is_sample {
        return Some(RejectReason::Sample);
    }
    None
}

fn refuse(
    release: &Release,
    parsed: &ParsedRelease,
    target: &Target,
    episodes: usize,
) -> Option<RejectReason> {
    if let Some(reason) = name_refusal(parsed, target) {
        return Some(reason);
    }
    if is_other_media(release) {
        return Some(RejectReason::NotVideo);
    }
    if parsed.codec == Codec::Av1 {
        return Some(RejectReason::UnsupportedCodec);
    }
    if parsed.source == Source::Cam {
        return Some(RejectReason::LowQuality);
    }
    if parsed.is_unsubbed_raw {
        return Some(RejectReason::UnsubbedRaw);
    }
    if release.protocol == FeedProtocol::Torznab && release.seeders == Some(0) {
        return Some(RejectReason::NoSeeders);
    }
    let is_huge = parsed.resolution == Resolution::Uhd2160 || parsed.source == Source::Remux;
    if target.profile == QualityProfile::Tv1080p && is_huge {
        return Some(RejectReason::AboveProfile);
    }
    let size = release.size_bytes?;
    let (smallest, largest) = size_bounds(target, parsed.resolution, episodes);
    if size < smallest {
        return Some(RejectReason::TooSmall);
    }
    (size > largest).then_some(RejectReason::TooLarge)
}

pub(crate) fn size_bounds(target: &Target, resolution: Resolution, episodes: usize) -> (u64, u64) {
    let is_uhd = resolution == Resolution::Uhd2160;
    if target.wanted == Wanted::Movie {
        return (250 * MIB, if is_uhd { 100 * GIB } else { 45 * GIB });
    }
    let each = match (target.profile, is_uhd) {
        (QualityProfile::Tv1080p, _) => 6 * GIB,
        (QualityProfile::Uhd4kOr1080p, true) => 25 * GIB,
        (QualityProfile::Uhd4kOr1080p, false) => 12 * GIB,
    };
    let episodes = episodes.max(1) as u64;
    (50 * MIB * episodes, each * episodes)
}

/// Standard categories are below 10000. Films are 2000 and shows are 5000.
fn is_other_media(release: &Release) -> bool {
    const OTHER: &[&str] = &[
        ".epub", ".mobi", ".azw3", ".pdf", ".cbr", ".cbz", ".exe", ".iso", ".zip", ".rar",
    ];
    let title = release.title.trim().to_ascii_lowercase();
    let standard = || release.categories.iter().filter(|number| **number < 10_000);
    let is_video = |number: &u32| matches!(number / 1000, 2 | 5);
    OTHER.iter().any(|extension| title.ends_with(extension))
        || (standard().next().is_some() && !standard().any(is_video))
}

/// A release that passed the fence, with its score.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub resolution: Resolution,
    pub cached: bool,
    pub(crate) fallback_audio: bool,
    confirmed_series: bool,
    pub release: Release,
    pub episodes: Vec<EpisodeKey>,
    pub points: i32,
}

impl Candidate {
    pub(crate) fn eligible(&self, upgrade: bool) -> bool {
        self.points > 0
            && (!upgrade || self.resolution == Resolution::Uhd2160 && !self.fallback_audio)
    }
}

fn guarded(target: &Target) -> bool {
    !target.is_anime
        && target
            .original_language
            .as_deref()
            .is_some_and(|l| l != "en")
}

/// The fence and the score together.
pub fn evaluate(release: &Release, target: &Target) -> Result<Candidate, RejectReason> {
    // Preserve slashes in ordinary feed titles. Only peel a title folder off a video.
    let path = std::path::Path::new(&release.title);
    let parsed = if release.title.contains('/') && crate::importer::is_video(path) {
        crate::importer::parse_video_path(path, target)
    } else {
        parse_for_target(&release.title, target)
    };
    let identity = matches_target(&parsed, &release.ids, target)?;
    if !target.is_anime
        && !identity.by_id
        && target.wanted != Wanted::Movie
        && (parsed.anime_release
            || release.categories.contains(&5070)
            || release
                .feed_id
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|part| {
                    part.eq_ignore_ascii_case("nyaa") || part.eq_ignore_ascii_case("subsplease")
                }))
    {
        return Err(RejectReason::WrongTitle);
    }
    let score = score_release(release, &parsed, target, identity.episodes.len());
    if let Some(reason) = score.rejected {
        return Err(reason);
    }
    Ok(Candidate {
        resolution: parsed.resolution,
        cached: false,
        confirmed_series: target.wanted != Wanted::Movie
            && (!guarded(target)
                || identity.by_id
                || (parsed.year.is_some() && parsed.year == target.year)),
        fallback_audio: language_points(release, &parsed, target) < 0,
        release: release.clone(),
        episodes: identity.episodes,
        points: score.points,
    })
}

/// Adjust only candidates which passed identity, quality and health checks.
pub(crate) fn prefer_alternatives(
    candidates: &mut [Candidate],
    cached: &BTreeSet<String>,
    usenet_failed: bool,
    movie: bool,
) {
    for c in candidates.iter_mut() {
        c.cached = c.release.protocol == FeedProtocol::Torznab
            && c.release
                .infohash
                .as_ref()
                .is_some_and(|h| cached.contains(h));
        if c.cached {
            c.points += 200;
        } else if usenet_failed && c.release.protocol == FeedProtocol::Newznab {
            c.points -= 250;
        }
    }
    // Source, codec and feed bonuses can exceed the gap between resolutions.
    // Keep usable audio first. For non-English live action, a matching series
    // ID or premiere year takes precedence over a cached remake.
    candidates.sort_by_key(|c| {
        let uhd = movie && c.resolution == Resolution::Uhd2160;
        let protocol = if !uhd {
            0
        } else if c.cached {
            2
        } else if (c.release.protocol == FeedProtocol::Newznab) != usenet_failed {
            1
        } else {
            0
        };
        std::cmp::Reverse((
            !c.fallback_audio,
            c.confirmed_series,
            uhd,
            protocol,
            c.points,
        ))
    });
}

/// Everything worth taking, best first.
pub fn rank_releases(releases: &[Release], target: &Target) -> Vec<Candidate> {
    let mut candidates: Vec<_> = releases
        .iter()
        .filter_map(|release| evaluate(release, target).ok())
        .filter(|candidate| candidate.points > 0)
        .collect();
    candidates
        .sort_by_key(|c| std::cmp::Reverse((!c.fallback_audio, c.confirmed_series, c.points)));
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parser::parse, types::Link};

    fn show(title: &str, wanted: Wanted) -> Target {
        Target {
            ids: ProviderIds {
                tmdb: Some(10),
                tvdb: Some(20),
                imdb: Some("tt0000030".into()),
            },
            title: title.into(),
            aliases: Vec::new(),
            year: Some(2015),
            country: None,
            original_language: Some("en".into()),
            is_anime: false,
            profile: QualityProfile::Uhd4kOr1080p,
            wanted,
            episode_map: EpisodeMap::new((1..=2).flat_map(|s| (1..=10).map(move |e| (s, e)))),
        }
    }

    fn film(title: &str, year: u16) -> Target {
        Target {
            year: Some(year),
            episode_map: EpisodeMap::default(),
            ..show(title, Wanted::Movie)
        }
    }

    fn release(title: &str) -> Release {
        Release {
            feed_id: "one".into(),
            feed_priority: 25,
            protocol: FeedProtocol::Newznab,
            title: title.into(),
            guid: Link::new(title),
            link: Some(Link::new("https://feed.example/get")),
            magnet: None,
            infohash: None,
            size_bytes: Some(3 * GIB),
            published_at: None,
            ids: ProviderIds::default(),
            seeders: None,
            peers: None,
            grabs: None,
            categories: Vec::new(),
            language: None,
        }
    }

    fn river(language: &str) -> Target {
        Target {
            ids: ProviderIds {
                tvdb: Some(13),
                imdb: Some("tt0000011".into()),
                ..ProviderIds::tmdb(10)
            },
            year: Some(2020),
            original_language: Some(language.into()),
            episode_map: EpisodeMap::new([(1, 1), (1, 2), (1, 3), (2, 1)])
                .with_episode_titles([((1, 1), "Pilot".into())]),
            ..show("River", Wanted::Episode((1, 1)))
        }
    }

    #[test]
    fn unmatched_prose_never_confirms_a_track() {
        let lupin = Target {
            title: "Lupin".into(),
            year: Some(2021),
            episode_map: EpisodeMap::new([(1, 1)])
                .with_episode_titles([((1, 1), "Chapter 1".into())]),
            ..river("fr")
        };
        for prose in ["GERMAN.LESSONS", "German.Lessons"] {
            let name = format!("Lupin.2021.S01E01.{prose}.1080p.WEB-DL-GRP");
            let parsed = parse_for_target(&name, &lupin);
            assert!(parsed.languages.is_empty(), "{name}");
            assert!(!parsed.is_dual_audio, "{name}");
            assert_eq!(name_refusal(&parsed, &lupin), None, "{name}");
        }
        for (target, prose) in [
            (&lupin, "Dual.Identity"),
            (&lupin, "French.Connection"),
            (&river("ja"), "Japanese.Dreams"),
            (&lupin, "The.One.Where.Joey.Speaks.French"),
            (&river("ja"), "Turning.Japanese"),
        ] {
            for tail in [
                format!("[ENG].{prose}.1080p"),
                format!("[ENG].{prose}.DDP5.1.1080p"),
                format!("[ENG].{prose}.AAC2.0.1080p"),
                format!("[ENG].{prose}.1080p.DDP5.1"),
                format!("[ENG].{}.1080p", prose.to_uppercase()),
                format!("{}.[ENG].1080p", prose.to_uppercase()),
            ] {
                let name = format!(
                    "{}.{}.S01E01.{tail}.WEB-DL-GRP",
                    target.title,
                    target.year.unwrap()
                );
                let parsed = parse_for_target(&name, target);
                assert_eq!(parsed.languages, ["en"], "{name}");
                assert!(!parsed.is_dual_audio, "{name}");
                assert_eq!(
                    evaluate(&release(&name), target).unwrap_err(),
                    RejectReason::WrongAudio,
                    "{name}"
                );
            }
        }
        for target in [&river("en"), &lupin] {
            let name = format!(
                "{}.{}.S01E01.Nobody.Speaks.German.DDP5.1.1080p.WEB-DL-GRP",
                target.title,
                target.year.unwrap()
            );
            let parsed = parse_for_target(&name, target);
            assert!(parsed.languages.is_empty(), "{name}");
            assert_eq!(parsed.possible_dub, Some("de"), "{name}");
            assert!(
                !evaluate(&release(&name), target).unwrap().eligible(false),
                "{name}"
            );
        }
    }

    #[test]
    fn unmatched_prose_cannot_make_a_dub_eligible_as_dual_audio() {
        let bear = Target {
            title: "The Bear".into(),
            year: Some(2022),
            episode_map: EpisodeMap::new([(1, 1)]).with_episode_titles([((1, 1), "System".into())]),
            ..river("en")
        };
        for tail in [
            "[GER].Dual.Identity",
            "[GER].Multi.Verse",
            "[GER].The.DL.Club",
            "DUAL.IDENTITY.[GER]",
            "MULTI.VERSE.[GER]",
            "DUAL.24.[GER]",
            "DUAL.A.[GER]",
            "MULTI.[note].VERSE.[GER]",
        ] {
            let name = format!("The.Bear.2022.S01E01.{tail}.2160p.WEB-DL.DV.HEVC-GRP");
            let parsed = parse_for_target(&name, &bear);
            assert_eq!(parsed.languages, ["de"], "{name}");
            assert!(!parsed.is_dual_audio, "{name}");
            assert!(
                !evaluate(&release(&name), &bear).unwrap().eligible(false),
                "{name}"
            );
        }
    }

    #[test]
    fn leading_german_tags_survive_episode_prose_and_media_specs() {
        let target = river("en");
        for (tail, dual) in [
            ("GERMAN.Der.Lehrer.1080p", false),
            ("GERMAN.DER.lehrer.1080p", false),
            ("GERMAN.1080p", false),
            ("GERMAN.DD.2160p", false),
            ("GERMAN.MULTI.1080p", true),
            ("GERMAN.Pilot.1080p", false),
        ] {
            let name = format!("River.2020.S01E01.{tail}.WEB-DL-GRP");
            let parsed = parse_for_target(&name, &target);
            assert_eq!(parsed.languages, ["de"], "{name}");
            assert_eq!(parsed.is_dual_audio, dual, "{name}");
        }
    }

    #[test]
    fn explicit_multiple_audio_markers_survive_episode_prose() {
        let target = river("en");
        for tail in [
            "[Dual].Episode.Title.1080p",
            "[Multi].Episode.Title.1080p",
            "Dual.Audio.Episode.Title.1080p",
            "Multi.Audio.Episode.Title.1080p",
            "DUAL.Episode.Title.1080p",
            "Episode.Title.DUAL.1080p",
            "Dual.1080p",
            "Pilot.Dual.1080p",
            "1080p.Dual",
        ] {
            let name = format!("River.2020.S01E01.{tail}.WEB-DL-GRP");
            assert!(parse_for_target(&name, &target).is_dual_audio, "{name}");
        }
    }

    #[test]
    fn provider_ids_do_not_hide_trailing_groups() {
        let tvdb = ProviderIds {
            tvdb: Some(13),
            ..Default::default()
        };
        let imdb = ProviderIds {
            imdb: Some("tt0000011".into()),
            ..Default::default()
        };
        for (group, suffix, ids) in [
            ("GER", " [tvdb-13]", &tvdb),
            ("GER", ".{tvdb-13}", &tvdb),
            ("GER", ".(tvdb-13)", &tvdb),
            ("GER", ".tvdb-13", &tvdb),
            ("ITA", " {tmdb-10}", &ProviderIds::tmdb(10)),
            ("FRE", " [imdb-tt0000011]", &imdb),
            ("GRP", " [imdb-tt0000011]", &imdb),
        ] {
            let name = format!("River.2020.S01E01.Pilot.1080p.WEB-DL-{group}{suffix}");
            let parsed = crate::parser::parse_for_episode(&name, Some("Pilot"));
            assert_eq!(parsed.release_group.as_deref(), Some(group), "{name}");
            assert_eq!(&parsed.ids, ids, "{name}");
            assert!(parsed.languages.is_empty(), "{name}");
            for lang in ["en", "ja"] {
                assert!(
                    evaluate(&release(&name), &river(lang))
                        .unwrap()
                        .eligible(false),
                    "{name}"
                );
            }
        }
        let mut matrix = film("The Matrix", 1999);
        matrix.ids = ProviderIds {
            imdb: Some("tt0133093".into()),
            ..ProviderIds::tmdb(603)
        };
        for (suffix, ids) in [
            ("", &ProviderIds::tmdb(603)),
            (" [imdb-tt0133093]", &matrix.ids),
        ] {
            let name = format!("The.Matrix.1999.1080p.BluRay-GER {{tmdb-603}}{suffix}");
            let parsed = parse(&name);
            assert_eq!(parsed.release_group.as_deref(), Some("GER"), "{name}");
            assert_eq!(&parsed.ids, ids, "{name}");
            assert!(parsed.languages.is_empty(), "{name}");
            assert!(
                evaluate(&release(&name), &matrix).unwrap().eligible(false),
                "{name}"
            );
        }
    }

    #[test]
    fn provider_ids_do_not_hide_leading_groups() {
        let mut anime = river("ja");
        anime.is_anime = true;
        for (group, title) in [
            (
                "Erai-raws",
                "River.2020.S01E01.Pilot.1080p.WEB-DL.[ENG][FRE]",
            ),
            ("SubsPlease", "River - 01 (1080p) [ABCD1234]"),
        ] {
            for id in [
                "{tvdb-13}",
                "[tvdb-13]",
                "(tvdb-13)",
                "tvdb-13",
                "tmdb-10.tvdb-13",
            ] {
                let name = format!("{id} [{group}] {title}");
                let parsed = parse(&name);
                assert_eq!(parsed.release_group.as_deref(), Some(group), "{name}");
                assert_eq!(parsed.title_tokens, ["river"], "{name}");
                assert_eq!(parsed.ids.tvdb, Some(13), "{name}");
                assert!(
                    evaluate(&release(&name), &anime).unwrap().eligible(false),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn catalogue_prefixes_survive_scoring_and_import() {
        use crate::{
            config::MediaRoots,
            importer::{Sidecars, import_completed},
        };

        let mut well = show("(Un)well", Wanted::Episode((1, 1)));
        well.year = Some(2020);
        let mut hana = show("HANA-KIMI", Wanted::Episode((1, 1)));
        hana.year = Some(2007);
        hana.ids = ProviderIds::tmdb(83104);
        let rec2 = film("[REC] 2", 2009);
        for (target, name) in [
            (
                &well,
                "(Un)well.S01E01.Essential.Oils.1080p.NF.WEB-DL-GRP.mkv",
            ),
            (
                &well,
                "(Un)well (2020) S01E01 Essential Oils 1080p WEB-DL-GRP.mkv",
            ),
            (&well, "(Group) (Un)well.S01E01.1080p.WEB-DL.mkv"),
            (
                &film("(Re)Assignment", 2016),
                "(Re)Assignment.2016.1080p.BluRay.x264-GRP.mkv",
            ),
            (
                &film("(Dis)Honesty: The Truth About Lies", 2015),
                "(Dis)Honesty.The.Truth.About.Lies.2015.1080p.WEB-DL-GRP.mkv",
            ),
            (
                &film("(500) Days of Summer", 2009),
                "(500).Days.of.Summer.2009.1080p.BluRay.x264-GRP.mkv",
            ),
            (&film("[REC]", 2007), "[REC].2007.1080p.BluRay.x264-GRP.mkv"),
            (&rec2, "[REC].2.2009.1080p.BluRay.x264-GRP.mkv"),
            (&rec2, "[SubsPlease] [REC].2.2009.1080p.mkv"),
            (
                &hana,
                "{tmdb-83104} HANA-KIMI.2007.S01E01.Special.Delivery.1080p.WEB-DL-GRP.mkv",
            ),
        ] {
            let candidate = evaluate(&release(name), target)
                .unwrap_or_else(|reason| panic!("{name}: {reason:?}"));
            assert!(candidate.eligible(false), "{name}");
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let roots = MediaRoots {
                movies_dir: root.join("movies"),
                tv_dir: root.join("tv"),
                staging_dir: root.join("stage"),
            };
            let job = root.join(name);
            let video = include_bytes!("../tests/data/video.mkv");
            std::fs::write(&job, video).unwrap();
            let imported = import_completed(&roots, root, &job, target, &Sidecars::default())
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(imported.files.len(), 1, "{name}");
            assert_eq!(imported.files[0].episodes, candidate.episodes, "{name}");
            assert_eq!(
                std::fs::read(&imported.files[0].path).unwrap(),
                video,
                "{name}"
            );
        }
    }

    #[test]
    fn an_english_series_id_does_not_outrank_a_better_torrent_without_ids_or_year() {
        let mut target = show("The Bear", Wanted::Episode((1, 1)));
        target.year = Some(2022);
        let mut usenet = release("The.Bear.S01E01.480p.HDTV.x264-GRP");
        usenet.ids.tvdb = target.ids.tvdb;
        usenet.feed_priority = 1;
        let mut torrent = release("The.Bear.S01E01.1080p.WEB-DL.H264-GRP");
        torrent.protocol = FeedProtocol::Torznab;
        torrent.feed_priority = 1;
        torrent.seeders = Some(20);

        let mut choices = rank_releases(&[usenet, torrent], &target);
        assert_eq!(choices.len(), 2);
        assert_eq!((choices[0].points, choices[1].points), (629, 389));
        prefer_alternatives(&mut choices, &BTreeSet::new(), false, false);
        assert_eq!(choices[0].release.protocol, FeedProtocol::Torznab);
    }

    #[test]
    fn bracketed_foreign_codes_rule_out_dubs_of_english_originals() {
        let mut shrek = film("Shrek", 2001);
        shrek.is_anime = true;
        let mut simpsons = show("The Simpsons", Wanted::Episode((1, 1)));
        simpsons.is_anime = true;
        let blue = show("Blue", Wanted::Episode((1, 1)));
        for (target, name, expected) in [
            (&shrek, "Shrek (2001) [1080p BluRay][ITA]", -581),
            (&simpsons, "The.Simpsons.S01E01.1080p.WEB-DL.[SPA]", -591),
            (&simpsons, "The Simpsons S01E01 [1080p WEB-DL][ITA]", -591),
            (&simpsons, "The Simpsons S01E01 [1080p][GER]", -681),
            (&blue, "[TGx] Blue S01E01 1080p WEB-DL [GER]", -591),
        ] {
            let mut item = release(name);
            item.protocol = FeedProtocol::Torznab;
            item.feed_priority = 1;
            item.seeders = Some(20);
            let candidate = evaluate(&item, target).unwrap();
            assert_eq!(candidate.points, expected, "{name}");
            assert!(!candidate.eligible(false), "{name}");
        }
    }

    #[test]
    fn bracketed_codes_name_audio_unless_an_anime_release_lists_english() {
        let mut amelie = film("Amelie", 2001);
        amelie.original_language = Some("fr".into());
        let mut parasite = film("Parasite", 2019);
        parasite.original_language = Some("ko".into());
        let mut lupin = show("Lupin", Wanted::Episode((1, 1)));
        lupin.original_language = Some("fr".into());
        let mut spirited = film("Spirited Away", 2001);
        spirited.original_language = Some("ja".into());
        spirited.is_anime = true;
        for (target, name, wanted) in [
            (&amelie, "Amelie (2001) [1080p BluRay][ITA]", false),
            (&amelie, "Amelie (2001) [1080p BluRay][FRE]", true),
            (&parasite, "Parasite (2019) [2160p BluRay][GER]", false),
            (&lupin, "Lupin S01E01 [1080p WEB-DL][GER]", false),
            (&lupin, "[TGx] Lupin S01E01 [1080p WEB-DL][GER]", false),
            (&lupin, "Lupin S01E01 [1080p WEB-DL][FRE][ENG]", true),
            (&spirited, "Spirited Away (2001) [1080p BluRay][ITA]", false),
            (
                &spirited,
                "Spirited Away (2001) [1080p BluRay][ENG][FRE]",
                true,
            ),
        ] {
            assert_eq!(evaluate(&release(name), target).is_ok(), wanted, "{name}");
        }
    }

    #[test]
    fn matching_tvdb_releases_compete_on_quality_even_when_one_omits_the_year() {
        for (title, year, lower, higher) in [
            (
                "Doctor Who",
                2005,
                "Doctor.Who.2005.S01E01.480p.DVDRip.x264-GRP",
                "Doctor.Who.S01E01.1080p.BluRay.x264-GRP",
            ),
            (
                "Charmed",
                2018,
                "Charmed.2018.S01E01.720p.HDTV.x264-GRP",
                "Charmed.S01E01.2160p.WEB-DL.x265-GRP",
            ),
        ] {
            let mut target = show(title, Wanted::Episode((1, 1)));
            target.year = Some(year);
            let releases = [lower, higher].map(|name| {
                let mut item = release(name);
                item.ids.tvdb = target.ids.tvdb;
                item
            });
            let mut choices = rank_releases(&releases, &target);
            assert_eq!(choices.len(), 2);
            assert_eq!(choices[0].release.title, higher);
            prefer_alternatives(&mut choices, &BTreeSet::new(), false, false);
            assert_eq!(choices[0].release.title, higher);
        }
    }

    #[test]
    fn fansub_subtitle_codes_are_not_audio_tracks() {
        let mut target = show("Jujutsu Kaisen", Wanted::Episode((1, 1)));
        target.original_language = Some("ja".into());
        target.is_anime = true;
        for name in [
            "[Erai-raws] Jujutsu Kaisen - 01 [1080p][ENG][FRE]",
            "[Erai-raws] Jujutsu Kaisen - 01 [1080p][Multiple Subtitle]",
            "[Erai-raws] Jujutsu Kaisen - 01 [1080p][Multiple Subtitle][ENG][POR-BR][SPA-LA][SPA][ARA][FRE][GER][ITA][RUS]",
            "Jujutsu Kaisen S01E01 [1080p][ENG][POR-BR]",
        ] {
            let candidate = evaluate(&release(name), &target).unwrap();
            assert!(candidate.eligible(false), "{name}");
            assert_eq!(
                candidate.points,
                points("Jujutsu Kaisen S01E01 [1080p]", &target)
            );
        }
        for tags in [
            "[English Dub]",
            "[ENG DUB]",
            "[ENG][DUB]",
            "[Dub][ENG]",
            "[ENG][DUBBED]",
            "[GER][DUB]",
        ] {
            let name = format!("[Group] Jujutsu Kaisen - 01 [1080p]{tags}");
            assert_eq!(
                evaluate(&release(&name), &target).unwrap_err(),
                RejectReason::WrongAudio,
                "{name}"
            );
        }
        target.title = "Hana-Kimi".into();
        let dub = release("[Yameii] Hana-Kimi - S01E01 [English Dub] [CR WEB-DL 1080p]");
        assert_eq!(
            evaluate(&dub, &target).unwrap_err(),
            RejectReason::WrongAudio
        );
    }

    #[test]
    fn an_english_feed_label_alone_does_not_rule_out_original_audio() {
        let mut target = show("Signal", Wanted::Episode((1, 1)));
        target.original_language = Some("ko".into());
        let mut item = release("Signal.S01E01.1080p.WEB-DL");
        item.language = Some("en".into());
        let candidate = evaluate(&item, &target).unwrap();
        assert!(candidate.eligible(false));
        assert!(candidate.points < points("Signal.S01E01.KOREAN.1080p.WEB-DL", &target));
        item.title = "Signal.S01E01.ENG.DUB.1080p.WEB-DL".into();
        assert_eq!(
            evaluate(&item, &target).unwrap_err(),
            RejectReason::WrongAudio
        );
    }

    #[test]
    fn cantonese_dual_audio_matches_the_catalogue_alias() {
        let mut target = show("River", Wanted::Episode((1, 1)));
        let item = release("River.S01E01.CANTONESE.ENGLISH.DUAL.2160p.WEB-DL");
        target.original_language = Some("zh".into());
        let expected = evaluate(&item, &target).unwrap();
        target.original_language = Some("cn".into());
        let candidate = evaluate(&item, &target).unwrap();
        assert!(candidate.eligible(true));
        assert_eq!(candidate.points, expected.points);
    }

    #[test]
    fn confirmed_series_beats_a_cached_text_collision_even_without_dub_or_anime_tags() {
        let mut target = show("HANA-KIMI", Wanted::Episode((1, 1)));
        target.year = Some(2007);
        target.ids.tvdb = Some(83104);
        target.original_language = Some("ja".into());
        let mut exact = release("HANA-KIMI.2007.S01E01.1080p.VIKI.WEB-DL");
        let mut other = release("Hana-Kimi.S01E01.2160p.BluRay.HDR.x265");
        for tvdb in [target.ids.tvdb, None] {
            exact.ids.tvdb = tvdb;
            let ranked = rank_releases(&[other.clone(), exact.clone()], &target);
            assert_eq!(ranked.len(), 2);
            assert_eq!(ranked[0].release.title, exact.title);
        }
        exact.ids.tvdb = target.ids.tvdb;
        other.protocol = FeedProtocol::Torznab;
        other.infohash = Some("cached".into());
        let mut choices = [
            evaluate(&other, &target).unwrap(),
            evaluate(&exact, &target).unwrap(),
        ];
        prefer_alternatives(
            &mut choices,
            &BTreeSet::from(["cached".into()]),
            false,
            false,
        );
        assert!(choices[1].cached && choices[1].points > choices[0].points);
        assert_eq!(choices[0].release.title, exact.title);
        other.title = "Hana-Kimi.2026.S01E01.1080p".into();
        assert_eq!(
            evaluate(&other, &target).unwrap_err(),
            RejectReason::WrongYear
        );
    }

    #[test]
    fn animation_signals_require_catalogue_confirmation_for_live_action() {
        let mut target = show("Hana-Kimi", Wanted::Episode((1, 1)));
        target.original_language = Some("ja".into());
        for (feed, name) in [
            ("other", "Hana-Kimi.S01E01.CR.WEB-DL.1080p"),
            ("other", "Hana-Kimi.S01E01.Crunchyroll.1080p"),
            ("other", "[Group] Hana-Kimi S01E01 [1080p] [C2EBF1FD]"),
            ("prowlarr-9-nyaa-si", "Hana-Kimi.S01E01.1080p"),
            ("SubsPlease", "Hana-Kimi.S01E01.1080p"),
        ] {
            let mut item = release(name);
            item.feed_id = feed.into();
            assert_eq!(
                evaluate(&item, &target).unwrap_err(),
                RejectReason::WrongTitle,
                "{name}"
            );
            item.ids.tvdb = target.ids.tvdb;
            assert!(evaluate(&item, &target).unwrap().eligible(false), "{name}");
        }
        for original in ["ja", "ko", "fr", "es"] {
            target.original_language = Some(original.into());
            for tag in ["[English Dub]", "ENG.DUB", "ENGLISH.DUBBED", "English Dub"] {
                let mut item = release(&format!("Hana-Kimi.S01E01.{tag}.1080p.WEB-DL"));
                item.ids.tvdb = target.ids.tvdb;
                item.language = Some(original.into());
                assert_eq!(parse(&item.title).languages, ["en"]);
                assert_eq!(
                    evaluate(&item, &target).unwrap_err(),
                    RejectReason::WrongAudio
                );
            }
            let subs = release("Hana-Kimi.S01E01.[English Subs].1080p.WEB-DL");
            assert!(evaluate(&subs, &target).unwrap().eligible(false));
        }
    }

    #[test]
    fn verified_cache_precedes_usenet_only_within_the_movie_quality_tier() {
        let target = film("River", 2020);
        let make = |name, hash: Option<&str>| {
            let mut r = release(name);
            if let Some(hash) = hash {
                r.protocol = FeedProtocol::Torznab;
                r.infohash = Some(hash.into());
                r.feed_priority = 0;
                r.seeders = Some(100);
            }
            evaluate(&r, &target).unwrap()
        };
        let plain = make("River.2020.2160p", None);
        let hd = make("River.2020.1080p.BluRay.HDR.x265", Some("hd"));
        let uhd = make("River.2020.2160p", Some("uhd"));
        let other = make("River.2020.2160p.BluRay.HDR.x265", Some("other"));
        let cached = BTreeSet::from(["hd".into(), "uhd".into()]);
        let mut choices = [hd.clone(), other.clone(), plain.clone(), uhd.clone()];
        prefer_alternatives(&mut choices, &cached, false, true);
        assert_eq!(
            choices.each_ref().map(|c| c.release.infohash.as_deref()),
            [Some("uhd"), None, Some("other"), Some("hd")]
        );
        assert_eq!(
            choices.each_ref().map(|c| c.points),
            [
                uhd.points + 200,
                plain.points,
                other.points,
                hd.points + 200
            ]
        );
        let mut retry = [plain.clone(), other];
        prefer_alternatives(&mut retry, &cached, true, true);
        assert_eq!(retry[1].points, plain.points - 250);
        assert_eq!(retry[0].release.protocol, FeedProtocol::Torznab);
    }

    fn check(name: &str, target: &Target) -> Result<Vec<EpisodeKey>, RejectReason> {
        matches_target(&parse(name), &ProviderIds::default(), target).map(|found| found.episodes)
    }

    fn check_by_id(name: &str, target: &Target) -> Result<Vec<EpisodeKey>, RejectReason> {
        matches_target(&parse(name), &ProviderIds::tmdb(10), target).map(|found| found.episodes)
    }

    fn points(name: &str, target: &Target) -> i32 {
        let release = release(name);
        score_release(&release, &parse(name), target, 1).points
    }

    fn rejected(name: &str, target: &Target) -> Option<RejectReason> {
        score_release(&release(name), &parse(name), target, 1).rejected
    }

    #[test]
    fn a_longer_title_is_another_show_whatever_its_id_says() {
        let house = show("House", Wanted::Episode((1, 1)));
        let dragon = "House.of.the.Dragon.S01E01.1080p.WEB.H264-GRP";
        assert_eq!(check(dragon, &house), Err(RejectReason::WrongTitle));
        assert_eq!(check_by_id(dragon, &house), Err(RejectReason::WrongTitle));
        assert_eq!(check("House.S01E01.1080p.WEB", &house), Ok(vec![(1, 1)]));
        let dragon = show("House of the Dragon", Wanted::Episode((1, 1)));
        assert_eq!(
            check_by_id("House.S01E01.1080p", &dragon),
            Err(RejectReason::WrongTitle)
        );
    }

    #[test]
    fn a_conflicting_id_beats_a_perfect_title() {
        let target = show("Show", Wanted::Episode((1, 1)));
        let parsed = parse("Show.S01E01.1080p.WEB");
        for ids in [
            ProviderIds::tmdb(11),
            ProviderIds {
                tvdb: Some(21),
                ..ProviderIds::default()
            },
            ProviderIds {
                imdb: Some("tt0000031".into()),
                ..ProviderIds::default()
            },
            ProviderIds {
                tvdb: Some(21),
                ..ProviderIds::tmdb(10)
            },
        ] {
            assert_eq!(
                matches_target(&parsed, &ids, &target),
                Err(RejectReason::ConflictingId)
            );
        }
        assert_eq!(
            check("Show {tmdb-11} S01E01 1080p", &target),
            Err(RejectReason::ConflictingId)
        );
        assert_eq!(
            check_by_id("Different.S01E01.1080p", &target),
            Err(RejectReason::WrongTitle)
        );
        assert_eq!(
            check("Show.S01E01.[tmdb-11].[tmdb-10]", &target),
            Err(RejectReason::ConflictingId)
        );
        assert_eq!(
            check("Show.S01E01.[imdb-0000031]", &target),
            Err(RejectReason::ConflictingId)
        );
        let agreed = matches_target(&parsed, &ProviderIds::tmdb(10), &target).unwrap();
        assert!(agreed.by_id);
    }

    #[test]
    fn a_country_needs_a_reason() {
        let mut office = show("The Office", Wanted::Episode((1, 1)));
        let american = "The.Office.US.S01E01.720p.BluRay";
        assert_eq!(check(american, &office), Err(RejectReason::WrongTitle));
        assert!(check_by_id(american, &office).is_ok());
        office.country = Some("US".into());
        assert!(check(american, &office).is_ok());
        assert!(check("The.Office.UK.S01E01.720p", &office).is_err());
        office.country = Some("GB".into());
        assert!(check("The.Office.UK.S01E01.720p", &office).is_ok());
        office.aliases = vec!["The Office US".into()];
        assert!(check(american, &office).is_ok());
    }

    #[test]
    fn the_year_of_a_film() {
        let film = film("Halloween", 2018);
        assert!(check("Halloween.2018.1080p.BluRay", &film).is_ok());
        assert!(check("Halloween.2019.1080p.BluRay", &film).is_ok());
        assert_eq!(
            check("Halloween.1978.1080p", &film),
            Err(RejectReason::WrongYear)
        );
        assert_eq!(
            check("Halloween.1080p.BluRay", &film),
            Err(RejectReason::MissingYear)
        );
        assert_eq!(
            check_by_id("Halloween.1978.1080p", &film),
            Err(RejectReason::WrongYear)
        );
        assert_eq!(
            check("Halloween.Kills.2018.1080p", &film),
            Err(RejectReason::WrongTitle)
        );
        assert!(check_by_id("Halloween.Extended.Night.2018.1080p", &film).is_err());
        assert!(check_by_id("Halloween.Kills.2021.1080p", &film).is_err());
        assert_eq!(
            check("Halloween.S01E01.2018.1080p", &film),
            Err(RejectReason::NotAMovie)
        );
    }

    #[test]
    fn numbers_in_the_names_of_films() {
        let accepts = |title: &str, year: u16, name: &str| check(name, &film(title, year)).is_ok();
        assert!(accepts(
            "Blade Runner 2049",
            2017,
            "Blade.Runner.2049.2017.2160p.BluRay"
        ));
        assert!(!accepts(
            "Blade Runner 2049",
            2017,
            "Blade.Runner.2049.2160p.BluRay"
        ));
        assert!(!accepts(
            "Blade Runner",
            1982,
            "Blade.Runner.2049.2017.2160p"
        ));
        assert!(accepts(
            "Open Season 3",
            2010,
            "Open.Season.3.2010.1080p.BluRay"
        ));
        assert!(accepts(
            "Toy Story 3",
            2010,
            "Toy.Story.3.2010.1080p.BluRay"
        ));
        assert!(!accepts("Toy Story", 1995, "Toy.Story.3.2010.1080p.BluRay"));
        assert!(!accepts("Toy Story", 1995, "Toy.Story.3.1080p.BluRay"));
        assert!(accepts("Movie", 2019, "Movie.EXTENDED.2019.1080p.BluRay"));
        let wonder = film("Wonder Woman 1984", 2020);
        assert!(check("Wonder.Woman.1984.2020.2160p", &wonder).is_ok());
        assert!(check("Wonder.Woman.1984.1080p", &film("Wonder Woman", 2017)).is_err());
    }

    #[test]
    fn the_year_of_a_show() {
        let target = show("Show", Wanted::Episode((2, 1)));
        assert!(check("Show.2015.S02E01.1080p", &target).is_ok());
        assert!(
            check("Show.S02E01.2019.1080p", &target).is_ok(),
            "a later season"
        );
        assert_eq!(
            check("Show.2019.S02E01.1080p", &target),
            Err(RejectReason::WrongYear)
        );
        assert_eq!(
            check("Show.S02E01.1999.1080p", &target),
            Err(RejectReason::WrongYear)
        );
        let first = show("Show", Wanted::Episode((1, 1)));
        assert_eq!(
            check("Show.S01E01.2019.1080p", &first),
            Err(RejectReason::WrongYear)
        );
        let space = show("Space 1999", Wanted::Episode((1, 1)));
        assert!(check("Space.1999.S01E01.1080p", &space).is_ok());
    }

    #[test]
    fn only_the_wanted_episodes() {
        let one = show("Show", Wanted::Episode((1, 2)));
        assert_eq!(check("Show.S01E02.1080p", &one), Ok(vec![(1, 2)]));
        assert_eq!(
            check("Show.S01E01-E03.1080p", &one),
            Ok(vec![(1, 1), (1, 2), (1, 3)])
        );
        assert_eq!(
            check("Show.S01E03.1080p", &one),
            Err(RejectReason::WrongEpisode)
        );
        assert_eq!(
            check("Show.S01.1080p", &one),
            Err(RejectReason::WrongEpisode)
        );
        assert_eq!(
            check("Show.2015.1080p", &one),
            Err(RejectReason::NotAnEpisode)
        );
        assert_eq!(
            check("Show.S01E11.1080p", &one),
            Err(RejectReason::UnmappedEpisode)
        );

        let wanted = Wanted::Season {
            season: 2,
            episodes: (3..=10).collect(),
        };
        let season = show("Show", wanted);
        assert_eq!(check("Show.S02.1080p", &season).unwrap().len(), 10);
        assert_eq!(
            check("Show.S01.1080p", &season),
            Err(RejectReason::WrongEpisode)
        );
        assert_eq!(
            check("Show.S02E03.1080p", &season),
            Err(RejectReason::WrongEpisode)
        );
        assert_eq!(
            check("Show.S01-S02.1080p", &season),
            Err(RejectReason::SeveralSeasons)
        );
    }

    #[test]
    fn a_bare_number_needs_a_map() {
        let name = "[Group] Show - 12 [1080p]";
        let mut target = show("Show", Wanted::Episode((2, 2)));
        assert_eq!(
            check(name, &target),
            Ok(vec![(2, 2)]),
            "ten in the first season"
        );
        let pack = "[Group] Show - 11-20 [1080p]";
        let episodes = (1..=10).collect();
        let season = Wanted::Season {
            season: 2,
            episodes,
        };
        assert_eq!(
            check(pack, &show("Show", season.clone())).unwrap().len(),
            10
        );

        // An episode is missing from the catalogue, so counting would be a guess.
        target.episode_map = EpisodeMap::new([(1, 1), (1, 3), (2, 1), (2, 2)]);
        assert_eq!(check(name, &target), Err(RejectReason::UnmappedEpisode));
        let mut unknown = show("Show", season);
        unknown.episode_map = EpisodeMap::default();
        assert_eq!(check(pack, &unknown), Err(RejectReason::UnmappedEpisode));

        target.episode_map = target.episode_map.with_absolute([(12, (2, 2))]);
        assert_eq!(check(name, &target), Ok(vec![(2, 2)]));
        assert_eq!(target.episode_map.absolute_number((2, 2)), Some(12));
    }

    #[test]
    fn seasons_as_another_catalogue_splits_them() {
        // One season of 24 here is two of 12 there.
        let split = (1..=24).map(|n| (((n - 1) / 12 + 1, (n - 1) % 12 + 1), (1, n)));
        let map = EpisodeMap::new((1..=24).map(|n| (1, n))).with_alternate(split);
        let mut target = show("Show", Wanted::Episode((1, 13)));
        target.episode_map = map;
        assert_eq!(check("Show.S02E01.1080p", &target), Ok(vec![(1, 13)]));
        assert_eq!(check("Show.S01E13.1080p", &target), Ok(vec![(1, 13)]));
        let wanted = Wanted::Season {
            season: 1,
            episodes: (13..=24).collect(),
        };
        let second_half = Target {
            wanted,
            ..target.clone()
        };
        assert_eq!(check("Show.S02.1080p", &second_half).unwrap().len(), 12);

        // Both have an S02E01, and they are not the same episode.
        target.episode_map =
            EpisodeMap::new([(1, 1), (1, 2), (2, 1)]).with_alternate([((2, 1), (1, 2))]);
        target.wanted = Wanted::Episode((2, 1));
        assert_eq!(
            check("Show.S02E01.1080p", &target),
            Err(RejectReason::UnmappedEpisode)
        );
    }

    #[test]
    fn a_show_that_airs_daily() {
        let mut target = show("Show", Wanted::Episode((1, 2)));
        target.episode_map = target.episode_map.with_dates([
            ((2024, 3, 9), (1, 2)),
            ((2024, 3, 10), (1, 3)),
            ((2024, 3, 10), (1, 4)),
        ]);
        assert_eq!(
            check("Show.2024.03.09.1080p.WEB", &target),
            Ok(vec![(1, 2)])
        );
        assert_eq!(
            check("Show.2024.03.10.1080p.WEB", &target),
            Err(RejectReason::UnmappedEpisode)
        );
    }

    #[test]
    fn long_shows_stay_at_1080p() {
        let seasons = |sizes: &[u32]| -> Vec<_> {
            (0..)
                .zip(sizes)
                .map(|(number, &episodes)| SeasonSize { number, episodes })
                .collect()
        };
        assert!(is_long_tv_series(&seasons(&[0, 1, 1, 1, 1, 1])));
        assert!(
            !is_long_tv_series(&seasons(&[90, 1, 1, 1, 1])),
            "specials do not count"
        );
        assert!(is_long_tv_series(&seasons(&[0, 60])));
        assert!(!is_long_tv_series(&seasons(&[0, 59])));

        let mut target = show("Show", Wanted::Episode((1, 1)));
        assert_eq!(rejected("Show.S01E01.2160p.WEB.HEVC", &target), None);
        target.profile = quality_profile(&seasons(&[0, 60]));
        for name in [
            "Show.S01E01.2160p.WEB.HEVC",
            "Show.S01E01.1080p.BluRay.REMUX",
        ] {
            assert_eq!(
                rejected(name, &target),
                Some(RejectReason::AboveProfile),
                "{name}"
            );
        }
        assert_eq!(rejected("Show.S01E01.1080p.WEB.H264", &target), None);
    }

    #[test]
    fn what_is_never_taken() {
        let target = film("Movie", 2019);
        for (name, reason) in [
            (
                "Movie.2019.2160p.WEB-DL.AV1-GRP",
                RejectReason::UnsupportedCodec,
            ),
            ("[Sample] Movie 2019 1080p", RejectReason::Sample),
            ("Movie.2019.1080p.HDCAM.x264", RejectReason::LowQuality),
            ("Movie.2019.TS.x264", RejectReason::LowQuality),
            ("Movie 2019.epub", RejectReason::NotVideo),
            ("[RAW] Movie 2019 1080p", RejectReason::UnsubbedRaw),
        ] {
            assert_eq!(rejected(name, &target), Some(reason), "{name}");
            assert_eq!(points(name, &target), REJECTED);
        }
        let name = "Movie.2019.1080p.WEB.H264-GRP";
        let with = |change: &dyn Fn(&mut Release)| {
            let mut release = release(name);
            change(&mut release);
            score_release(&release, &parse(name), &target, 1).rejected
        };
        assert_eq!(
            with(&|release| release.seeders = Some(0)),
            None,
            "Usenet has no seeders"
        );
        let torrent = |seeders| {
            with(&move |release| {
                release.protocol = FeedProtocol::Torznab;
                release.seeders = seeders;
            })
        };
        assert_eq!(torrent(Some(0)), Some(RejectReason::NoSeeders));
        assert_eq!(torrent(None), None);
        assert_eq!(
            with(&|r| r.categories = vec![7000, 7020]),
            Some(RejectReason::NotVideo)
        );
        assert_eq!(with(&|r| r.categories = vec![2040, 100_001]), None);
        assert_eq!(
            with(&|r| r.size_bytes = Some(MIB)),
            Some(RejectReason::TooSmall)
        );
        assert_eq!(
            with(&|r| r.size_bytes = Some(60 * GIB)),
            Some(RejectReason::TooLarge)
        );
        assert_eq!(with(&|r| r.size_bytes = None), None);
    }

    #[test]
    fn languages_move_a_release_up_or_down() {
        let target = film("Movie", 2019);
        let plain = points("Movie.2019.1080p.BluRay.x264-GRP", &target);
        let both = points("Movie.2019.GERMAN.DL.1080p.BluRay.x264-GRP", &target);
        let only = points("Movie.2019.GERMAN.1080p.BluRay.x264-GRP", &target);
        assert_eq!(plain - both, 700);
        assert_eq!(plain - only, 1200);
        let mut tagged = release("Movie.2019.DUBLADO.1080p.BluRay.x264-GRP");
        let parsed = parse(&tagged.title);
        assert_eq!(score_release(&tagged, &parsed, &target, 1).points, plain);
        tagged.language = Some("pt".into());
        assert_eq!(score_release(&tagged, &parsed, &target, 1).points, only);
        assert!(
            both > 0 && only < 0,
            "the first is a last resort, the second is not"
        );

        let mut swedish = target.clone();
        swedish.original_language = Some("sv".into());
        assert_eq!(
            points("Movie.2019.SWEDISH.1080p.BluRay.x264-GRP", &swedish),
            plain
        );

        let mut anime = show("Show", Wanted::Episode((1, 1)));
        anime.is_anime = true;
        anime.original_language = Some("ja".into());
        let dual = points("Show.S01E01.JAPANESE.ENGLISH.1080p.BluRay.x264-GRP", &anime);
        let untagged = points("Show.S01E01.1080p.BluRay.x264-GRP", &anime);
        assert_eq!(dual - untagged, 50);
        assert_eq!(
            points(
                "[Group] Show - 01 [Dual Audio][1080p][BluRay][x264]",
                &anime
            ),
            dual
        );
        assert!(points("Show.S01E01.GERMAN.DL.1080p.BluRay.x264-GRP", &anime) < untagged);
    }

    #[test]
    fn usenet_wins_and_the_feed_decides_the_rest() {
        let target = film("Movie", 2019);
        let usenet = release("Movie.2019.1080p.WEB.H264-GRP");
        let mut torrent = usenet.clone();
        torrent.protocol = FeedProtocol::Torznab;
        torrent.seeders = Some(500);
        let mut preferred = usenet.clone();
        preferred.feed_priority = 1;
        let mut wrong = usenet.clone();
        wrong.title = "Another.Movie.2019.1080p.WEB".into();
        let ranked = rank_releases(&[torrent, wrong, usenet, preferred], &target);
        let order: Vec<_> = ranked
            .iter()
            .map(|c| (c.release.protocol, c.release.feed_priority))
            .collect();
        assert_eq!(
            order,
            [
                (FeedProtocol::Newznab, 1),
                (FeedProtocol::Newznab, 25),
                (FeedProtocol::Torznab, 25)
            ]
        );
    }

    #[test]
    fn format_evidence_and_feed_suffixes() {
        for name in ["Dune.2021.S01E01.1080p", "Dune.2021.1x01.1080p"] {
            assert!(check_by_id(name, &film("Dune", 2021)).is_err());
        }
        assert!(check_by_id("It.1990.S01E01.1080p", &film("It", 2017)).is_err());
        for (title, year, name) in [
            ("2001", 1968, "2001.1968.1080p"),
            ("1917", 2019, "1917.2019.1080p"),
            ("Amélie", 2001, "Amelie.2001.1080p"),
            ("Trailer Park Boys", 2006, "Trailer.Park.Boys.2006.1080p"),
        ] {
            assert!(check(name, &film(title, year)).is_ok(), "{name}");
        }
        let tv = show("River", Wanted::Episode((1, 1)));
        for (end, ok) in [("Trailer.mkv", false), ("AAC", true)] {
            let mut r = release(&format!("River.S01E01.1080p.WEB-DL.{end}"));
            r.size_bytes = None;
            assert_eq!(evaluate(&r, &tv).is_ok(), ok);
        }
    }

    #[test]
    fn foreign_audio_with_joined_channel_counts_never_qualifies_for_upgrades() {
        let target = film("River", 2020);
        for audio in [
            "GERMAN DDP5 1",
            "GERMAN DD5 1",
            "GERMAN DD5_1",
            "GERMAN AAC2 0",
            "GERMAN AAC2-0",
            "GERMAN DDP5",
            "FRENCH DDP5 1",
            "GERMAN DDP7.1",
        ] {
            let mut item = release(&format!("River.2020.{audio}.2160p.WEB-DL.x264"));
            item.language = Some("en".into());
            let candidate = evaluate(&item, &target).unwrap();
            assert_eq!(candidate.resolution, Resolution::Uhd2160);
            assert!(candidate.points < 0, "{audio}");
            assert!(!candidate.eligible(true), "{audio}");
        }
    }

    #[test]
    fn audio_codecs_keep_dub_tags_for_selection_and_upgrades() {
        let codecs = [
            "DD", "DD+", "DDP", "AC", "AC3", "EAC", "EAC3", "E-AC-3", "AAC", "DTS", "PCM", "LPCM",
            "MP3", "FLAC", "OPUS", "TRUEHD",
        ];
        let layouts = [
            "", " 5.1", " 2.0", " 7.1", ".5.1", ".2.0", ".7.1", " 5 1", " 2 0", " 7 1", "-5-1",
            "-2-0",
        ];
        let joined = [
            "DD5", "DDP5", "DD5 1", "DDP5 1", "DD+5 1", "DDP5.1", "DDP7.1", "AAC2 0", "DD2.0",
            "AAC2.0",
        ];
        let audio_specs = codecs
            .into_iter()
            .flat_map(|codec| layouts.map(|layout| format!("{codec}{layout}")))
            .chain(joined.map(String::from));
        let english = film("River", 2020);
        for audio in audio_specs {
            for (tag, code) in [("GERMAN", "de"), ("FRENCH", "fr"), ("ENGLISH", "en")] {
                for (name, resolution, wanted, unwanted) in [
                    (
                        format!("River 2020 {tag} {audio} 2160p WEB-DL H 265-GRP"),
                        Resolution::Uhd2160,
                        835,
                        -365,
                    ),
                    (
                        format!("River.2020.{tag}.{audio}.1080p.BluRay-GRP"),
                        Resolution::Hd1080,
                        725,
                        -475,
                    ),
                ] {
                    let item = release(&name);
                    assert_eq!(parse(&name).languages, [code], "{name}");
                    if code != "en" {
                        let dub = evaluate(&item, &english).unwrap();
                        assert_eq!(dub.points, unwanted, "{name}");
                        assert!(!dub.eligible(false), "{name}");
                        assert!(!dub.eligible(true), "{name}");
                    }
                    let mut original = english.clone();
                    original.original_language = Some(code.into());
                    let candidate = evaluate(&item, &original).unwrap();
                    assert_eq!(candidate.resolution, resolution, "{name}");
                    assert_eq!(candidate.points, wanted, "{name}");
                    assert!(candidate.eligible(false), "{name}");
                    assert_eq!(
                        candidate.eligible(true),
                        resolution == Resolution::Uhd2160,
                        "{name}"
                    );
                }
            }
        }
    }

    #[test]
    fn selection_and_upgrade_use_the_whole_release_metadata_span() {
        let english = film("River", 2020);
        let mut german = english.clone();
        german.original_language = Some("de".into());
        let check = |name: &str| {
            let mut item = release(name);
            item.language = Some("en".into());
            let dub =
                evaluate(&item, &english).unwrap_or_else(|reason| panic!("{name}: {reason:?}"));
            assert!(!dub.eligible(false) && !dub.eligible(true), "{name}");
            item.language = None;
            for (item, target) in [
                (&item, &german),
                (&release(&name.replace("GERMAN", "ENGLISH")), &english),
            ] {
                let candidate = evaluate(item, target).unwrap();
                assert!(
                    candidate.eligible(false) && candidate.eligible(true),
                    "{name}"
                );
            }
        };
        let mut layouts = 0;
        for codec in [
            "DD",
            "DD+",
            "DDP",
            "DDP+",
            "AC",
            "AC3",
            "EAC",
            "EAC3",
            "E-AC-3",
            "E-AC3",
            "AAC",
            "DTS",
            "DTS-HD",
            "DTS-HD MA",
            "TRUEHD",
            "ATMOS",
            "PCM",
            "LPCM",
            "MP3",
            "FLAC",
            "OPUS",
            "",
        ] {
            for (main, bass) in [(1, 0), (2, 0), (5, 1), (6, 1), (7, 1)] {
                for gap in ["", " ", ".", "-", "+", "_"] {
                    if codec.is_empty() && !gap.is_empty() {
                        continue;
                    }
                    for sep in [" ", ".", "-", "+", "_"] {
                        for suffix in ["", "CH", " ch"] {
                            let audio = format!("{codec}{gap}{main}{sep}{bass}{suffix}");
                            check(&format!("River.2020.GERMAN.{audio}.2160p.WEB-DL.x264-GRP"));
                            check(&format!("River.2020.2160p.GERMAN.{audio}.WEB-DL.x264-GRP"));
                            layouts += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(layouts, 9525);
        for tail in [
            "GERMAN DD",
            "WEB-DL GERMAN DD-GRP",
            "GERMAN OPUS",
            "GERMAN AC",
            "GERMAN EAC",
            "GERMAN PCM",
            "GERMAN MP3",
            "GERMAN WEB DD",
            "GERMAN DV DD",
            "GERMAN BD DD",
            "GERMAN HD DD",
            "GERMAN 5.1 DD",
            "GERMAN Studio Edition DD",
        ] {
            check(&format!("River.2020.2160p.{tail}"));
            check(&format!("River.2020.{tail}.2160p"));
        }
    }

    #[test]
    fn audio_layouts_preserve_dub_scores_and_upgrade_decisions() {
        for audio in [
            "DD 5 1",
            "DD+5 1",
            "DD+ 5 1",
            "DD-5-1",
            "DD 2 0",
            "DD.5.1",
            "DDP 5 1",
            "DDP+5 1",
            "AAC 2 0",
            "AC 5 1",
            "AC 2 0",
            "EAC 5 1",
            "E-AC-3 5 1",
            "E-AC-3 2 0",
            "E AC 3 5 1",
            "PCM 5 1",
            "PCM 2 0",
            "LPCM 5 1",
            "LPCM 2 0",
            "MP3 2 0",
            "DDP5.1",
            "DDP5 1",
            "DD5 1",
            "AAC2 0",
            "DDP5",
            "DDP7.1",
        ] {
            for (languages, original, points) in [
                ("GERMAN", "en", -365),
                ("FRENCH", "en", -365),
                ("SPANISH", "en", -365),
                ("ENGLISH", "en", 835),
                ("ENGLISH GERMAN", "en", 835),
                ("GERMAN", "de", 835),
                ("FRENCH", "fr", 835),
            ] {
                let mut target = film("River", 2020);
                target.original_language = Some(original.into());
                let name = format!("River 2020 {languages} {audio} 2160p WEB-DL H 265-GRP");
                let candidate = evaluate(&release(&name), &target).unwrap();
                assert_eq!(candidate.points, points, "{name} ({original})");
                assert_eq!(candidate.eligible(false), points > 0, "{name} ({original})");
                assert_eq!(candidate.eligible(true), points > 0, "{name} ({original})");
            }
        }
    }

    #[test]
    fn audio_layout_spacing_does_not_change_eligibility() {
        for codec in ["DD", "DDP", "AAC"] {
            for layout in ["2.0", "5.1", "7.1"] {
                for gap in ["", "."] {
                    for (languages, original, eligible) in [
                        ("GERMAN", "en", false),
                        ("GERMAN.FRENCH", "en", false),
                        ("ENGLISH", "en", true),
                        ("GERMAN", "de", true),
                    ] {
                        let mut target = film("River", 2020);
                        target.original_language = Some(original.into());
                        let name = format!(
                            "River.2020.{languages}.{codec}{gap}{layout}.2160p.WEB-DL.x264"
                        );
                        let candidate = evaluate(&release(&name), &target).unwrap();
                        assert_eq!(candidate.eligible(false), eligible, "{name} ({original})");
                        assert_eq!(candidate.eligible(true), eligible, "{name} ({original})");
                    }
                }
            }
        }
    }

    #[test]
    fn explicit_foreign_title_tag_beats_default_english_feed_language() {
        let target = film("Movie", 2019);
        let plain = release("Movie.2019.1080p.BluRay.x264-GRP");
        let mut german_dl = release("Movie.2019.GERMAN.DL.1080p.BluRay.x264-GRP");
        german_dl.language = Some("en".into());
        let mut german_only = release("Movie.2019.GERMAN.1080p.BluRay.x264-GRP");
        german_only.language = Some("en".into());
        let plain_pts = evaluate(&plain, &target).unwrap().points;
        let german_dl_pts = evaluate(&german_dl, &target).unwrap().points;
        let german_only_pts = evaluate(&german_only, &target).unwrap().points;
        assert_eq!(
            plain_pts - german_dl_pts,
            700,
            "{german_dl_pts} vs {plain_pts}"
        );
        assert!(german_only_pts < 0, "{german_only_pts}");

        let sails = show("Black Sails", Wanted::Episode((1, 2)));
        let ep2 = release("Black.Sails.S01E02.II.1080p.BluRay.x264-GRP");
        assert_eq!(evaluate(&ep2, &sails).unwrap().points, plain_pts);
    }

    #[test]
    fn paired_audio_tags_survive_translated_and_exact_episode_titles() {
        for year in [2007, 2026] {
            for anime in [false, true] {
                let mut target = show("HANA-KIMI", Wanted::Episode((1, 1)));
                target.year = Some(year);
                target.original_language = Some("ja".into());
                target.is_anime = anime;
                target.episode_map = target
                    .episode_map
                    .with_episode_titles([((1, 1), "The Journey".into())]);
                for (open, close) in [('[', ']'), ('(', ')'), ('{', '}')] {
                    let tag = |text: &str| format!("{open}{text}{close}");
                    let check = |tags: String, accepted: bool| {
                        for prose in ["Die.Reise", "The.Journey"] {
                            for text in [format!("{tags}.{prose}"), format!("{prose}.{tags}")] {
                                let name =
                                    format!("HANA-KIMI.{year}.S01E01.{text}.1080p.WEB-DL-GRP");
                                let item = release(&name);
                                let result = evaluate(&item, &target);
                                assert_eq!(
                                    result.err(),
                                    (!accepted).then_some(RejectReason::WrongAudio),
                                    "anime={anime}: {name}"
                                );
                                assert_eq!(
                                    rank_releases(&[item], &target).len(),
                                    usize::from(accepted),
                                    "anime={anime}: {name}"
                                );
                            }
                        }
                    };
                    for language in ["German", "Ger", "de"] {
                        check(tag(language), false);
                    }
                    for language in ["FRE", "SPA"] {
                        let list = tag("ENG") + &tag(language);
                        check(list.clone(), anime);
                        check(list + &tag("DUB") + &tag("GER"), false);
                    }
                }
            }
        }
    }

    #[test]
    fn explicit_audio_survives_both_sides_of_translated_episode_titles() {
        for year in [2007, 2026] {
            for anime in [false, true] {
                let mut target = show("HANA-KIMI", Wanted::Episode((1, 1)));
                target.year = Some(year);
                target.original_language = Some("ja".into());
                target.is_anime = anime;
                let item =
                    |tag: &str| release(&format!("HANA-KIMI.{year}.S01E01.{tag}.1080p.WEB-DL-GRP"));
                for (tag, prose, episode) in [
                    ("[GER]", "Der.Anfang", "Pilot"),
                    ("[ITA]", "La.Vie", "Pilot"),
                    ("ITALIAN", "La.Vita", "Pilot"),
                    ("GERMAN", "Originaltitel", "Pilot"),
                    ("[GER]", "Pilot", "Ger"),
                    ("ENGLISH.DUB", "Die.Reise", "English"),
                    ("[SPA]", "El.Viaje", "The Journey"),
                    ("[ENG][DUB]", "Die.Reise", "The Journey"),
                    ("[Dub][ENG]", "Die.Reise", "The Journey"),
                    ("[English Dub]", "Die.Reise", "The Journey"),
                    ("GERMAN.DUB", "Der.Anfang", "Pilot"),
                    ("GERMAN.DL", "Der.Anfang", "Pilot"),
                    ("FRENCH.DUBBED", "Le.Depart", "Pilot"),
                ] {
                    target.episode_map =
                        EpisodeMap::new([(1, 1)]).with_episode_titles([((1, 1), episode.into())]);
                    for text in [format!("{tag}.{prose}"), format!("{prose}.{tag}")] {
                        let dub = item(&text);
                        assert!(
                            rank_releases(&[dub], &target).is_empty(),
                            "{year} anime={anime}: {text}"
                        );
                    }
                    assert_eq!(
                        rank_releases(&[item(&format!("[JPN].{prose}"))], &target).len(),
                        1,
                        "{year} {anime} {prose}: {:?}",
                        evaluate(&item(&format!("[JPN].{prose}")), &target)
                    );
                }
                for (title, prose) in [
                    ("The French Connection (Part 1)", "French.Connection"),
                    ("The Italian Job Part I", "Italian.Job"),
                    ("The Italian Job (1)", "The.Italian.Job"),
                    ("German Dreams", "German.Dreams"),
                    ("German", "GERMAN"),
                    ("The French Connection Part One", "French.Connection"),
                    ("The Spanish Prisoner", "The.Spanish.Prisoner"),
                ] {
                    target.episode_map =
                        EpisodeMap::new([(1, 1)]).with_episode_titles([((1, 1), title.into())]);
                    assert_eq!(rank_releases(&[item(prose)], &target).len(), 1, "{title}");
                }
                assert_eq!(
                    rank_releases(&[item("[ENG][FRE].Die.Reise")], &target).len(),
                    usize::from(anime)
                );
            }
        }
    }

    #[test]
    fn translated_episode_prose_cannot_hide_a_dub() {
        let mut target = show("Alpha", Wanted::Episode((1, 1)));
        target.episode_map =
            EpisodeMap::new([(1, 1)]).with_episode_titles([((1, 1), "The Teacher".into())]);
        let plain = release("Alpha.S01E01.1080p.WEB-DL.x264-GRP");
        for suffix in [
            "Der.Lehrer.German.1080p.BluRay.x264-WvF",
            "Le.Prof.French.1080p.BluRay.x264-GRP",
            "Der.Lehrer.German.DL.1080p.WEB-DL",
            "Der.Lehrer.German.Dubbed.1080p.WEB-DL",
            "Il.Prof.iTALiAN.1080p.WEB-DL",
            "GERMAN.AMZN.WEB-DL.1080p",
            "Der.Anfang.German.1080p.WEB-DL",
            "Pilot.German.1080p.WEB-DL",
        ] {
            let mut dub = release(&format!("Alpha.S01E01.{suffix}"));
            dub.language = Some("en".into());
            let ranked = rank_releases(&[dub.clone(), plain.clone()], &target);
            assert_eq!(ranked[0].release.title, plain.title, "{suffix}");
            let candidate = evaluate(&dub, &target).unwrap();
            assert!(candidate.fallback_audio, "{suffix}");
            if !suffix.contains("German.DL.") {
                assert!(candidate.points < 0, "{suffix}");
            }
        }
    }

    #[test]
    fn catalogue_spellings_keep_originals_and_reject_adjacent_dubs() {
        let item = |prose: &str| release(&format!("Alpha.S01E01.{prose}.1080p.WEB-DL-GRP"));
        for original in ["en", "ja"] {
            let mut target = show("Alpha", Wanted::Episode((1, 1)));
            target.original_language = Some(original.into());
            let plain = evaluate(&release("Alpha.S01E01.1080p.WEB-DL-GRP"), &target)
                .unwrap()
                .points;
            for (title, prose) in [
                ("German & Proud", "GERMAN.AND.PROUD"),
                ("German & Proud", "GERMAN.PROUD"),
                ("Russian Sleep, The", "RUSSIAN.SLEEP"),
                ("The German Part One", "The.German"),
                ("The German Part I", "The.German"),
                ("Italian, The", "The.Italian"),
                ("German, A", "A.German"),
                ("Italian, An", "An.Italian"),
            ] {
                target.episode_map =
                    EpisodeMap::new([(1, 1)]).with_episode_titles([((1, 1), title.into())]);
                let ranked = rank_releases(&[item(prose)], &target);
                assert_eq!(ranked.len(), 1, "{original}: {title} as {prose}");
                assert_eq!(ranked[0].points, plain, "{original}: {title} as {prose}");
                for dub in [
                    format!("GERMAN.{prose}"),
                    format!("[GER].{prose}"),
                    format!("{prose}.GERMAN"),
                    format!("{prose}.[ITA]"),
                ] {
                    assert!(
                        rank_releases(&[item(&dub)], &target).is_empty(),
                        "{original}: {title} as {dub}"
                    );
                }
            }
        }
    }

    #[test]
    fn catalogue_variants_cannot_hide_dubs_of_unrelated_prose_or_films() {
        for original in ["en", "ja"] {
            let mut target = show("Alpha", Wanted::Episode((1, 1)));
            target.original_language = Some(original.into());
            for (title, prose) in [
                ("Pilot", "Der.Anfang.GERMAN"),
                ("The German Part One", "Der.Anfang.GERMAN"),
                ("German, The", "GERMAN.Der.Anfang"),
                ("Ger, The", "[GER].The.German"),
                ("The German Part I", "GERMAN.DUB"),
            ] {
                target.episode_map =
                    EpisodeMap::new([(1, 1)]).with_episode_titles([((1, 1), title.into())]);
                let dub = release(&format!("Alpha.S01E01.{prose}.1080p.WEB-DL-GRP"));
                assert!(
                    rank_releases(&[dub], &target).is_empty(),
                    "{original}: {title} as {prose}"
                );
            }
        }

        let mut amelie = film("Amelie", 2001);
        amelie.original_language = Some("fr".into());
        let dub = release("Amelie (2001) [1080p BluRay][ITA]");
        assert!(rank_releases(&[dub], &amelie).is_empty());
    }

    #[test]
    fn catalogue_episode_titles_do_not_trigger_foreign_language_penalties() {
        let mut friends = show("Friends", Wanted::Episode((10, 13)));
        friends.episode_map = EpisodeMap::new([(10, 13)])
            .with_episode_titles([((10, 13), "The One Where Joey Speaks French".into())]);
        let plain = evaluate(&release("Friends.S10E13.1080p.BluRay.x264-GRP"), &friends)
            .unwrap()
            .points;
        let clean =
            release("Friends.S10E13.The.One.Where.Joey.Speaks.French.1080p.BluRay.x264-GRP");
        assert_eq!(evaluate(&clean, &friends).unwrap().points, plain);

        let dubbed =
            release("Friends.S10E13.The.One.Where.Joey.Speaks.French.GERMAN.1080p.BluRay.x264-GRP");
        assert!(evaluate(&dubbed, &friends).unwrap().points < 0);

        for (ep_title, rel_title) in [
            (
                "The German",
                "Example.S01E01.The.German.1080p.BluRay.x264-GRP",
            ),
            (
                "The German",
                "Example.S01E01.REPACK.The.German.1080p.BluRay.x264-GRP",
            ),
            (
                "Double Dutch",
                "Example.S01E01.Double.Dutch.1080p.BluRay.x264-GRP",
            ),
        ] {
            let mut target = show("Example", Wanted::Episode((1, 1)));
            target.episode_map =
                EpisodeMap::new([(1, 1)]).with_episode_titles([((1, 1), ep_title.into())]);
            assert_eq!(
                evaluate(&release(rel_title), &target).unwrap().points,
                plain,
                "{rel_title}"
            );
        }

        // Foreign dub beside 5.1 or GER after episode title must be rejected even if feed says en.
        let mut river = show("River", Wanted::Episode((1, 1)));
        river.episode_map =
            EpisodeMap::new([(1, 1)]).with_episode_titles([((1, 1), "The German".into())]);
        for name in [
            "River.S01E01.The.German.GERMAN.5.1.1080p.WEB-DL.x264-GRP",
            "River.S01E01.The.German.GER.1080p.WEB-DL.x264-GRP",
        ] {
            let mut rel = release(name);
            rel.language = Some("en".into());
            assert!(
                evaluate(&rel, &river).unwrap().points < 0,
                "{name} should be negative"
            );
        }

        // Two explicitly foreign tracks with neither English nor original must never be eligible.
        let english_show = show("Example", Wanted::Episode((1, 1)));
        for name in [
            "Example.S01E01.GERMAN.FRENCH.1080p.WEB-DL.x264-GRP",
            "Example.S01E01.GERMAN.FRENCH.DUAL.1080p.WEB-DL.x264-GRP",
        ] {
            let mut rel = release(name);
            rel.language = Some("en".into());
            assert!(
                evaluate(&rel, &english_show).unwrap().points < 0,
                "{name} should be negative"
            );
        }
        // Explicit English or original language remains eligible.
        let mut french_show = show("Example", Wanted::Episode((1, 1)));
        french_show.original_language = Some("fr".into());
        assert!(
            evaluate(
                &release("Example.S01E01.GERMAN.FRENCH.1080p.WEB-DL.x264-GRP"),
                &french_show
            )
            .unwrap()
            .points
                > 0
        );
        assert!(
            evaluate(
                &release("Example.S01E01.ENGLISH.GERMAN.1080p.WEB-DL.x264-GRP"),
                &english_show
            )
            .unwrap()
            .points
                > 0
        );
    }
}
