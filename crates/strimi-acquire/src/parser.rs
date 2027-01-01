//! Reads the name of a release.
//!
//! Resolve identifiers and structural boundaries, mask catalogue titles,
//! classify tracks and quality, then reject clips. The original spellings
//! of masked words are unavailable to either downstream classifier.

use std::{collections::HashMap, ops::Range, sync::LazyLock};

use isolang::Language;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::{scoring::Target, types::ProviderIds};

pub const VIDEO_EXTENSIONS: &[&str] = &["mkv", "mp4", "m4v", "mov", "avi", "ts", "m2ts", "webm"];
const OTHER_EXTENSIONS: &[&str] = &["wmv", "nzb", "torrent", "srt", "ass"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Resolution {
    #[default]
    Unknown,
    Sd480,
    Hd720,
    Hd1080,
    Uhd2160,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Source {
    Remux,
    Bluray,
    WebDl,
    WebRip,
    Hdtv,
    /// Filmed in a cinema, or taken from a copy that was never meant to leave one.
    Cam,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Codec {
    Hevc,
    Avc,
    Av1,
    #[default]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hdr {
    DolbyVision,
    Hdr10,
    #[default]
    None,
}

/// Which part of a title a release says it holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum EpisodeSpec {
    /// No season and no episode anywhere in the name.
    #[default]
    Movie,
    SingleEpisode {
        season: u32,
        episode: u32,
    },
    MultiEpisode {
        season: u32,
        episodes: Vec<u32>,
    },
    SeasonPack {
        season: u32,
    },
    /// Several seasons at once. Nothing ever asks for this.
    MultiSeason {
        first: u32,
        last: u32,
    },
    /// A number counted from the start of the show.
    AbsoluteEpisode(u32),
    AbsolutePack(u32, u32),
    Daily {
        year: u16,
        month: u8,
        day: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedRelease {
    pub title_tokens: Vec<String>,
    pub year: Option<u16>,
    /// The year stands behind the episode, so it is about the season.
    pub year_follows_episode: bool,
    pub resolution: Resolution,
    pub source: Source,
    pub codec: Codec,
    pub hdr: Hdr,
    /// Two letter codes in the order they were named.
    pub languages: Vec<&'static str>,
    // Unmatched prose can end with a language. Ranking must not assume
    // original audio, but this is not evidence of a second track.
    pub(crate) possible_dub: Option<&'static str>,
    pub is_dual_audio: bool,
    /// The first language named is neither English nor Japanese. `GERMAN.DL` is
    /// one of these, and so is `SWEDISH` alone.
    pub foreign_first_dl: bool,
    pub release_group: Option<String>,
    pub is_sample: bool,
    /// Straight from a broadcast, without subtitles anybody here can read.
    pub is_unsubbed_raw: bool,
    pub episode_spec: EpisodeSpec,
    /// Ids that are written in the name itself.
    pub ids: ProviderIds,
    pub conflicting_ids: bool,
    pub(crate) explicit_episode: bool,
    pub(crate) anime_release: bool,
    /// Everything before the year or the technical part. A film called
    /// `Open Season 3` is only recognised by this.
    pub(crate) words_before_year: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum Role {
    Unmasked,
    CatalogueTitle,
}

#[derive(Debug)]
struct Word {
    role: Role,
    text: String,
    /// Byte range in the normalized name, before folding case.
    span: Range<usize>,
    uppercase: bool,
    scene_case: bool,
    /// Part of an explicit audio spec, including separated channel digits.
    audio: bool,
    /// Number of words in a paired tag starting here, or zero otherwise.
    tag_words: usize,
    /// Includes the remaining words of paired tags such as [POR-BR].
    in_tag: bool,
    /// What stood between this word and the one before.
    gap: String,
}

impl Word {
    fn new(text: &str, gap: String, start: usize) -> Self {
        let uppercase = text.bytes().all(|b| b.is_ascii_uppercase());
        Self {
            role: Role::Unmasked,
            uppercase,
            scene_case: text.bytes().skip(1).any(|b| b.is_ascii_uppercase()),
            span: start..start + text.len(),
            text: text.to_lowercase(),
            audio: false,
            tag_words: 0,
            in_tag: false,
            gap,
        }
    }

    fn is_technical(&self) -> bool {
        self.audio || is_technical(&self.text)
    }

    fn number(&self) -> Option<u32> {
        digits(&self.text)
    }

    /// The separator joins this word to the one before, like `01-12`.
    fn is_joined(&self) -> bool {
        self.gap.contains(['-', '~', '&', '+'])
    }

    fn is_spaced_dash(&self) -> bool {
        self.gap.len() > 1 && self.gap.contains('-') && self.gap.contains([' ', '_'])
    }

    fn is_range(&self) -> bool {
        self.gap.contains(['-', '~'])
    }
}

fn digits(text: &str) -> Option<u32> {
    (text.len() <= 4 && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// `05` and `05v2`.
fn versioned(text: &str) -> Option<u32> {
    let number = match text.split_once('v') {
        Some((number, version)) if version.len() == 1 && digits(version).is_some() => number,
        _ => text,
    };
    digits(number)
}

/// Lower case and without accents. Apostrophes vanish instead of splitting a
/// word, because `Bob's` is written `Bobs` in most names.
fn fold(text: &str) -> String {
    normalize(text).to_lowercase()
}

fn normalize(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for letter in text.nfkd().filter(|letter| !is_combining_mark(*letter)) {
        match letter {
            '\'' | '\u{2018}' | '\u{2019}' | '\u{2bc}' | '`' => {}
            'ß' => folded.push_str("ss"),
            'æ' | 'Æ' => folded.push_str("ae"),
            'œ' | 'Œ' => folded.push_str("oe"),
            'ø' | 'Ø' => folded.push('o'),
            'ł' | 'Ł' => folded.push('l'),
            'đ' | 'Đ' | 'ð' | 'Ð' => folded.push('d'),
            'þ' | 'Þ' => folded.push_str("th"),
            // Some names use the long dashes. They mean the same here.
            '\u{2010}'..='\u{2015}' | '\u{2212}' => folded.push('-'),
            other => folded.push(other),
        }
    }
    folded
}

fn closing_bracket(open: char) -> Option<char> {
    match open {
        '[' => Some(']'),
        '(' => Some(')'),
        '{' => Some('}'),
        _ => None,
    }
}

fn words(normalized: &str) -> Vec<Word> {
    let mut tag = None;
    let mut found = Vec::new();
    let (mut start, mut gap) = (None, String::new());
    for (offset, letter) in normalized.char_indices() {
        if letter.is_alphanumeric() {
            start.get_or_insert(offset);
            continue;
        }
        if let Some(at) = start.take() {
            found.push(Word::new(
                &normalized[at..offset],
                std::mem::take(&mut gap),
                at,
            ));
        }
        // Record the pair here, while the last closing delimiter is still
        // available even when there is no following word.
        if let Some(close) = closing_bracket(letter) {
            tag = Some((found.len(), close));
        } else if let Some((start, close)) = tag
            && letter == close
        {
            if start < found.len() {
                found[start].tag_words = found.len() - start;
                for word in &mut found[start..] {
                    word.in_tag = true;
                }
            }
            tag = None;
        }
        gap.push(letter);
    }
    if let Some(at) = start {
        found.push(Word::new(&normalized[at..], gap, at));
    }
    let mut start = 0;
    while start < found.len() {
        let len = audio_spec_len(&found[start..], normalized.ends_with('+'));
        for word in &mut found[start..start + len] {
            word.audio = true;
        }
        start += len.max(1);
    }
    found
}

/// The words of a title, ready to compare.
pub fn title_words(title: &str) -> Vec<String> {
    words(&normalize(title))
        .into_iter()
        .map(|word| word.text)
        .collect()
}

/// Two titles are the same when these are equal. Joining the words makes
/// `S.W.A.T.` and `SWAT` one title, and `and` counts as little as `&`.
pub(crate) fn title_key<S: AsRef<str>>(words: &[S]) -> String {
    let key: String = words
        .iter()
        .map(AsRef::as_ref)
        .filter(|word| *word != "and")
        .collect();
    if key.is_empty() {
        words.iter().map(AsRef::as_ref).collect()
    } else {
        key
    }
}

fn without_extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, extension))
            if VIDEO_EXTENSIONS
                .iter()
                .chain(OTHER_EXTENSIONS)
                .any(|known| extension.eq_ignore_ascii_case(known)) =>
        {
            stem
        }
        _ => name,
    }
}

fn is_resolution_number(number: u32) -> bool {
    matches!(number, 360 | 480 | 576 | 720 | 1080 | 2160)
}

fn is_year(number: u32) -> bool {
    (1888..=2099).contains(&number)
}

fn resolution(word: &str) -> Option<Resolution> {
    Some(match word {
        "2160p" | "4k" | "uhd" => Resolution::Uhd2160,
        "1080p" | "1080i" => Resolution::Hd1080,
        "720p" => Resolution::Hd720,
        "480p" | "480i" | "576p" | "576i" | "360p" => Resolution::Sd480,
        _ => return None,
    })
}

/// Declarative scene release language format tokens loaded from
/// `scene_languages.json`. Deliberately excludes generic audio words such as
/// `dublado`, bare two-letter codes that collide with Roman numerals, editions,
/// or group names, and obscure prose words.
fn release_language_tag(tag: &str) -> Option<&'static str> {
    static TAGS: LazyLock<HashMap<String, &'static str>> = LazyLock::new(|| {
        let raw: HashMap<String, Vec<String>> =
            serde_json::from_str(include_str!("scene_languages.json"))
                .expect("scene_languages.json must be valid JSON");
        let mut map = HashMap::new();
        for (iso, aliases) in raw {
            let code = Language::from_639_1(&iso)
                .and_then(|language| language.to_639_1())
                .expect("scene_languages.json keys must be valid ISO 639-1 codes");
            for alias in aliases {
                map.insert(alias, code);
            }
        }
        map
    });
    TAGS.get(tag).copied()
}

fn is_audio_qualifier(word: &str) -> bool {
    matches!(
        word,
        "dub" | "dubbed" | "dublado" | "dublada" | "audio" | "dl"
    )
}

/// Language at `index` inside a release name, excluding the trailing release
/// group (`index >= end`) and technical markers. Two-letter ISO-639-1 codes
/// only count when bracketed (`[en]`), paired with a hyphenated region
/// (`PT-BR`), or adjacent to an explicit audio marker (`DUBLADO.PT`).
fn release_language(words: &[Word], index: usize, end: usize) -> Option<&'static str> {
    if index >= end {
        return None;
    }
    let word = &words[index];
    if word.is_technical() || is_technical_in_company(&word.text) {
        return None;
    }
    if let Some(code) = release_language_tag(&word.text) {
        return Some(code);
    }
    if word.text.len() != 2 {
        return None;
    }
    let next = words.get(index + 1).filter(|_| index + 1 < end);
    let bracketed = word.tag_words == 1;
    let locale_pair = next.is_some_and(|next| {
        next.gap == "-"
            && next.text.len() == 2
            && next.text.bytes().all(|b| b.is_ascii_alphabetic())
            && !next.is_technical()
            && !is_technical_in_company(&next.text)
    });
    let next_to_audio = word.uppercase && audio_bound(&words[..end], index);
    if bracketed || locale_pair || next_to_audio {
        return Language::from_639_1(&word.text).and_then(|language| language.to_639_1());
    }
    None
}

/// Structured ISO names and codes for feed metadata attributes.
pub(crate) fn feed_language(value: &str) -> Option<String> {
    static NAMES: LazyLock<HashMap<String, &'static str>> = LazyLock::new(|| {
        let mut names = HashMap::new();
        for language in isolang::languages() {
            if let Some(code) = language.to_639_1() {
                names.insert(fold(language.to_name()), code);
                if let Some(local) = language.to_autonym() {
                    names.insert(fold(local), code);
                }
            }
        }
        names
    });
    let tag = fold(value.trim());
    crate::languages::language(&tag).or_else(|| {
        let code = NAMES
            .get(&tag)
            .copied()
            .or_else(|| release_language_tag(&tag))?;
        crate::languages::language(code)
    })
}

#[derive(serde::Deserialize)]
struct AudioCodecs<'a> {
    #[serde(borrow)]
    standalone: Vec<&'a str>,
    #[serde(borrow)]
    contextual: Vec<&'a str>,
}

static AUDIO: LazyLock<AudioCodecs<'static>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("audio_codecs.json")).expect("valid audio formats")
});

fn audio_separator(word: &Word) -> bool {
    word.gap
        .chars()
        .all(|c| c.is_whitespace() || matches!(c, '.' | '_' | '-' | '+'))
}

fn channel_pair(main: &str, bass: &str) -> bool {
    matches!((main, bass), ("5" | "7" | "6", "1") | ("2" | "1", "0"))
}

/// The first digit can be attached to the last codec component. Consume the
/// same layout and optional channel unit regardless of how the codec was split.
fn layout_len(words: &[Word], attached: Option<&str>) -> usize {
    let offset = usize::from(attached.is_none());
    let Some(bass) = words.get(offset).filter(|w| audio_separator(w)) else {
        return 0;
    };
    let main = attached.unwrap_or_else(|| &words[0].text);
    let digit = bass.text.strip_suffix("ch").unwrap_or(&bass.text);
    if !channel_pair(main, digit) {
        return 0;
    }
    let unit = digit == bass.text
        && words
            .get(offset + 1)
            .is_some_and(|w| audio_separator(w) && w.text == "ch");
    offset + 1 + usize::from(unit)
}

fn codec_stem(word: &str) -> (&str, Option<&str>) {
    match word.strip_suffix(['1', '2', '5', '6', '7']) {
        Some(stem) => (stem, Some(&word[stem.len()..])),
        None => (word, None),
    }
}

/// Recognise the longest codec first. Only its final component can carry
/// a channel digit. Bare abbreviations such as DD can still be title words.
fn audio_spec_len(words: &[Word], trailing_plus: bool) -> usize {
    let word = words[0].text.as_str();
    let mut following = words[1..]
        .iter()
        .take_while(|w| audio_separator(w))
        .map(|w| codec_stem(&w.text));
    let (stem, attached) = codec_stem(word);
    let (codec_len, attached) = match (word, following.next(), following.next()) {
        ("e", Some(("ac", None)), Some(("3", digit)))
        | ("dts", Some(("hd", None)), Some(("ma", digit))) => (3, digit),
        ("e", Some(("ac3", digit)), _)
        | ("ac" | "eac", Some(("3", digit)), _)
        | ("dts", Some(("hd" | "ma", digit)), _) => (2, digit),
        _ if AUDIO.standalone.contains(&stem) || AUDIO.contextual.contains(&stem) => (1, attached),
        _ => return 0,
    };
    let tail = &words[codec_len..];
    let layout = layout_len(tail, attached);
    if attached.is_some() || (layout > 0 && audio_separator(&tail[0])) {
        return codec_len + layout;
    }
    let plus = tail
        .first()
        .map_or(trailing_plus, |w| w.gap.starts_with('+'));
    if plus
        && tail
            .first()
            .is_some_and(|w| matches!(w.text.as_str(), "1" | "2" | "5" | "6" | "7"))
    {
        return codec_len + 1;
    }
    if codec_len > 1 || plus || AUDIO.standalone.contains(&word) {
        codec_len
    } else {
        0
    }
}

/// Words that are never part of a title.
fn is_technical(word: &str) -> bool {
    resolution(word).is_some()
        || AUDIO.standalone.contains(&word)
        || matches!(
            word,
            "x264"
                | "x265"
                | "h264"
                | "h265"
                | "hevc"
                | "avc"
                | "av1"
                | "xvid"
                | "divx"
                | "vc1"
                | "10bit"
                | "8bit"
                | "bluray"
                | "bdrip"
                | "brrip"
                | "bdremux"
                | "bdmv"
                | "webdl"
                | "webrip"
                | "hdtv"
                | "pdtv"
                | "sdtv"
                | "dvdrip"
                | "dvd"
                | "dvdscr"
                | "remux"
                | "hdr"
                | "hdr10"
                | "hdr10plus"
                | "hlg"
                | "dovi"
                | "repack"
                | "proper"
                | "hdcam"
                | "camrip"
                | "telesync"
                | "hdts"
                | "multisub"
                | "multisubs"
        )
}

/// Words that are technical only next to other technical words. `Cam`, `Web` and
/// `German` all appear in titles.
fn is_technical_in_company(word: &str) -> bool {
    subtitle_marker(word)
        || matches!(
            word,
            "web"
                | "dl"
                | "rip"
                | "bd"
                | "blu"
                | "ray"
                | "cam"
                | "ts"
                | "tc"
                | "telecine"
                | "scr"
                | "screener"
                | "r5"
                | "dv"
                | "dolby"
                | "vision"
                | "dual"
                | "multi"
                | "audio"
                | "dubbed"
                | "dub"
                | "multiple"
                | "nordic"
                | "internal"
                | "complete"
                | "batch"
                | "h"
                | "x"
                | "hdr10p"
                | "imax"
                | "extended"
                | "uncut"
                | "unrated"
                | "remastered"
                | "theatrical"
                | "nf"
                | "amzn"
                | "dsnp"
                | "hmax"
                | "max"
                | "hulu"
                | "atvp"
                | "pcok"
                | "pmtp"
                | "cr"
                | "sdr"
                | "raw"
                | "raws"
                | "dd51"
                | "ddp51"
                | "aac51"
                | "ma"
                | "hd"
                | "2ch"
                | "6ch"
                | "8ch"
                | "vp9"
        )
}

fn technical_pair(word: &str, next: &Word) -> bool {
    matches!(
        (word, next.text.as_str()),
        ("h" | "x", "264" | "265")
            | ("web", "dl" | "rip")
            | ("blu", "ray")
            | ("10" | "8" | "12", "bit")
    )
}

fn is_media_spec(words: &[Word], index: usize, end: usize) -> bool {
    let word = words[index].text.as_str();
    (words[index].is_technical() && !matches!(word, "repack" | "proper"))
        || words.get(index + 1).is_some_and(|next| {
            index + 1 < end
                && (technical_pair(word, next) || layout_len(&words[index..end], None) > 0)
        })
}

fn locale_region(words: &[Word], index: usize, end: usize) -> bool {
    index > 0
        && words[index].gap == "-"
        && words[index].text.len() == 2
        && words[index].text.bytes().all(|b| b.is_ascii_alphabetic())
        && release_language(words, index - 1, end).is_some()
}

/// Marks every technical word. A doubtful one counts when what follows it does,
/// or when nothing follows it.
fn technical(words: &[Word], end: usize) -> Vec<bool> {
    let mut marks = vec![false; words.len()];
    let next_mark = |index: usize, marks: &[bool]| index + 1 >= end || marks[index + 1];
    let mut audio_follows = false;
    for index in (0..end).rev() {
        let word = words[index].text.as_str();
        let next = words.get(index + 1);
        let pair = next.is_some_and(|next| technical_pair(word, next));
        // Keep a title such as 2.0 (2018) intact outside technical company.
        let length = layout_len(&words[index..end], None);
        let layout = index > 0 && length > 0 && next_mark(index + length - 1, &marks);
        if layout {
            marks[index..index + length].fill(true);
        }
        let company = next_mark(index, &marks);
        let contextual = is_technical_in_company(word);
        marks[index] = words[index].is_technical()
            || pair
            || layout
            || (company && contextual)
            || ((company || audio_follows)
                && (locale_region(words, index, end)
                    || release_language(words, index, end).is_some()));
        // A bare codec can connect a language to metadata through WEB or DV.
        // It cannot turn title words such as Vision or Max into metadata.
        audio_follows =
            (company || audio_follows) && (contextual || AUDIO.contextual.contains(&word));
    }
    marks
}

enum Known {
    Tmdb(i64),
    Tvdb(i64),
    Imdb(String),
}

/// `tt0133093`, `tmdb-603`, `tmdbid=603` and `tvdb 81189`.
fn provider_id(words: &[Word]) -> Option<(Known, usize)> {
    let word = words.first()?.text.as_str();
    if let Some(number) = word.strip_prefix("tt")
        && (7..=10).contains(&number.len())
        && number.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Some((Known::Imdb(word.to_owned()), 1));
    }
    let value = &words.get(1)?.text;
    let number = || value.parse::<i64>().ok().filter(|id| *id > 0);
    let id = match word {
        "tmdb" | "tmdbid" => Known::Tmdb(number()?),
        "tvdb" | "tvdbid" => Known::Tvdb(number()?),
        "imdb" | "imdbid" => {
            let digits = value.strip_prefix("tt").unwrap_or(value);
            digits.parse::<i64>().ok().filter(|id| *id > 0)?;
            Known::Imdb(value.clone())
        }
        _ => return None,
    };
    Some((id, 2))
}

/// Where the season or episode stands, and what it says.
struct Marker {
    start: usize,
    end: usize,
    spec: EpisodeSpec,
}

fn is_season_number(number: u32) -> bool {
    number <= 99 || (1900..=2099).contains(&number)
}

/// `s01e02`, `s01e02e03`, `s01e02v2` and `t01e02`.
fn season_and_episodes(word: &str) -> Option<(u32, Vec<u32>)> {
    let rest = word.strip_prefix(['s', 't'])?;
    let mut parts = rest.split('e');
    let season = digits(parts.next()?).filter(|number| is_season_number(*number))?;
    let episodes: Vec<_> = parts.map(versioned).collect::<Option<_>>()?;
    (!episodes.is_empty()).then_some((season, episodes))
}

/// `1x02`. The second number needs two digits, so `16x9` is left alone.
fn season_by_episode(word: &str) -> Option<(u32, Vec<u32>)> {
    let (season, episode) = word.split_once('x')?;
    if !(2..=3).contains(&episode.len()) || season.len() == 3 {
        return None;
    }
    let season = digits(season).filter(|number| is_season_number(*number))?;
    Some((season, vec![digits(episode)?]))
}

fn after_letter(word: &str, letter: &str) -> Option<u32> {
    word.strip_prefix(letter).and_then(versioned)
}

fn season_word(word: &str) -> Option<u32> {
    after_letter(word, "s").filter(|number| is_season_number(*number))
}

fn is_season_name(word: &str) -> bool {
    matches!(
        word,
        "season" | "seasons" | "temporada" | "temporadas" | "saison" | "staffel" | "series"
    )
}

fn is_episode_name(word: &str) -> bool {
    matches!(
        word,
        "ep" | "eps" | "episode" | "episodes" | "cap" | "capitulo" | "episodio" | "chapter"
    )
}

fn spec_of(season: u32, mut episodes: Vec<u32>) -> EpisodeSpec {
    episodes.sort_unstable();
    episodes.dedup();
    match episodes.as_slice() {
        [episode] => EpisodeSpec::SingleEpisode {
            season,
            episode: *episode,
        },
        _ => EpisodeSpec::MultiEpisode { season, episodes },
    }
}

fn find_marker(words: &[Word], technical: &[bool]) -> Option<Marker> {
    find_episode(words, technical)
        .or_else(|| find_date(words))
        .or_else(|| find_season(words))
        .or_else(|| find_tagged(words))
        .or_else(|| find_bare(words, technical))
}

fn find_episode(words: &[Word], technical: &[bool]) -> Option<Marker> {
    for (start, word) in words.iter().enumerate() {
        let text = word.text.as_str();
        let next = |step: usize| words.get(start + step).map(|word| word.text.as_str());
        let (season, episodes, end) = if let Some((season, episodes)) =
            season_and_episodes(text).or_else(|| season_by_episode(text))
        {
            (season, episodes, start + 1)
        } else if let Some(season) = season_word(text)
            && let Some(episode) = next(1).and_then(|next| after_letter(next, "e"))
        {
            (season, vec![episode], start + 2)
        } else if is_season_name(text)
            && let Some(season) = next(1).and_then(digits)
            && let Some(name) = next(2)
        {
            if is_episode_name(name) && next(3).and_then(versioned).is_some() {
                (season, vec![versioned(next(3)?)?], start + 4)
            } else if let Some(episode) = after_letter(name, "e") {
                (season, vec![episode], start + 3)
            } else {
                continue;
            }
        } else {
            continue;
        };
        let (episodes, end) = more_episodes(words, technical, season, episodes, end);
        return Some(Marker {
            start,
            end,
            spec: spec_of(season, episodes),
        });
    }
    None
}

/// Follows `S01E01-E03`, `S01E01-03`, `S01E01.E02` and `S01E01 - 03 [1080p]`.
fn more_episodes(
    words: &[Word],
    technical: &[bool],
    season: u32,
    mut episodes: Vec<u32>,
    mut end: usize,
) -> (Vec<u32>, usize) {
    while let Some(word) = words.get(end) {
        let last = episodes.last().copied().unwrap_or_default();
        let ends_here = end + 1 >= words.len() || technical[end + 1];
        let next = if let Some((other, more)) = season_and_episodes(&word.text) {
            (other == season).then(|| more.last().copied()).flatten()
        } else if let Some(episode) = after_letter(&word.text, "e") {
            Some(episode)
        } else {
            // A bare number after a spaced dash can start the name of the episode.
            word.number().filter(|number| {
                word.text.len() <= 3
                    && word.is_joined()
                    && !is_resolution_number(*number)
                    && (word.gap.len() == 1 || ends_here)
            })
        };
        let Some(next) = next.filter(|next| *next > last && next - last <= 100) else {
            break;
        };
        if word.is_range() {
            episodes.extend(last + 1..=next);
        } else {
            episodes.push(next);
        }
        end += 1;
    }
    (episodes, end)
}

fn find_date(words: &[Word]) -> Option<Marker> {
    words.windows(3).enumerate().find_map(|(start, window)| {
        let [year, month, day] = window else {
            return None;
        };
        if start == 0 || year.text.len() != 4 || month.text.len() != 2 || day.text.len() != 2 {
            return None;
        }
        let (year, month, day) = (year.number()?, month.number()?, day.number()?);
        let valid = jiff::civil::Date::new(
            i16::try_from(year).ok()?,
            i8::try_from(month).ok()?,
            i8::try_from(day).ok()?,
        );
        if !(1950..=2099).contains(&year) || valid.is_err() {
            return None;
        }
        Some(Marker {
            start,
            end: start + 3,
            spec: EpisodeSpec::Daily {
                year: u16::try_from(year).ok()?,
                month: u8::try_from(month).ok()?,
                day: u8::try_from(day).ok()?,
            },
        })
    })
}

fn find_season(words: &[Word]) -> Option<Marker> {
    words.iter().enumerate().find_map(|(start, word)| {
        let (season, mut end, named) = if let Some(season) = season_word(&word.text) {
            (season, start + 1, false)
        } else if is_season_name(&word.text) {
            let season = digits(&words.get(start + 1)?.text)?;
            (season, start + 2, true)
        } else {
            return None;
        };
        if !is_season_number(season) {
            return None;
        }
        let mut last = season;
        while let Some(next) = words.get(end) {
            // `Show S2 - 05` is an episode, `S01-S03` and `Seasons 1-3` are seasons.
            if let Some(number) = versioned(&next.text).filter(|_| next.text.len() <= 5) {
                if is_year(number) || is_resolution_number(number) {
                    break;
                }
                let follower = words.get(end + 1).filter(|word| word.is_range());
                if let Some(until) = follower.and_then(Word::number).filter(|n| *n > number) {
                    return Some(Marker {
                        start,
                        end: end + 2,
                        spec: spec_of(season, (number..=until.min(number + 200)).collect()),
                    });
                }
                if next.is_spaced_dash() {
                    return Some(Marker {
                        start,
                        end: end + 1,
                        spec: spec_of(season, vec![number]),
                    });
                }
                if !next.is_joined() || number <= last || !(named || next.text.len() <= 2) {
                    break;
                }
                last = number;
            } else if let Some(number) = season_word(&next.text) {
                last = last.max(number);
            } else if !(matches!(next.text.as_str(), "to" | "and" | "al" | "thru")
                || is_season_name(&next.text))
            {
                break;
            }
            end += 1;
        }
        let spec = if last > season {
            EpisodeSpec::MultiSeason {
                first: season,
                last,
            }
        } else {
            EpisodeSpec::SeasonPack { season }
        };
        Some(Marker { start, end, spec })
    })
}

fn absolute(words: &[Word], start: usize, at: usize) -> Option<Marker> {
    let number_at = |index: usize| {
        let text = words.get(index)?.text.as_str();
        versioned(text).or_else(|| after_letter(text, "e"))
    };
    let first = number_at(at)?;
    let last = words
        .get(at + 1)
        .filter(|word| word.is_range())
        .and_then(|_| number_at(at + 1))
        .filter(|last| *last > first && !is_resolution_number(*last) && !is_year(*last));
    Some(match last {
        Some(last) => Marker {
            start,
            end: at + 2,
            spec: EpisodeSpec::AbsolutePack(first, last),
        },
        None => Marker {
            start,
            end: at + 1,
            spec: EpisodeSpec::AbsoluteEpisode(first),
        },
    })
}

/// `Ep 05`, `Cap.085`, `E05` and `Episode 01-12`.
fn find_tagged(words: &[Word]) -> Option<Marker> {
    words.iter().enumerate().find_map(|(start, word)| {
        if is_episode_name(&word.text) {
            return absolute(words, start, start + 1);
        }
        let number = ["ep", "cap", "e"]
            .iter()
            .find_map(|tag| word.text.strip_prefix(tag))
            .filter(|number| number.len() >= 2)
            .and_then(versioned)?;
        let mut marker = absolute(words, start, start).unwrap_or(Marker {
            start,
            end: start + 1,
            spec: EpisodeSpec::AbsoluteEpisode(number),
        });
        marker.start = start;
        Some(marker)
    })
}

/// A number on its own is an episode when it is the last thing before the
/// technical part, or when a spaced dash stands on both sides.
fn find_bare(words: &[Word], technical: &[bool]) -> Option<Marker> {
    let end = (1..words.len())
        .find(|index| technical[*index])
        .unwrap_or(words.len());
    let plain = |index: usize| {
        versioned(&words[index].text)
            .filter(|number| !is_resolution_number(*number) && !is_year(*number))
    };
    if let Some(at) = end.checked_sub(1)
        && plain(at).is_some()
    {
        if at > 0 && words[at].is_range() && !words[at].is_spaced_dash() && plain(at - 1).is_some()
        {
            return absolute(words, at - 1, at - 1);
        }
        // `01 ~ 12` and `01 - 12` with spaces.
        if at > 1 && words[at].is_range() && plain(at - 1) == Some(1) {
            return absolute(words, at - 1, at - 1);
        }
        return absolute(words, at, at);
    }
    (0..end.saturating_sub(1))
        .find(|index| {
            plain(*index).is_some()
                && (*index == 0 || words[*index].is_spaced_dash())
                && words[index + 1].is_spaced_dash()
        })
        .and_then(|index| absolute(words, index, index))
}

fn find_year(words: &[Word], from: usize, to: usize) -> Option<usize> {
    (from..to.min(words.len()))
        .rev()
        .find(|index| words[*index].text.len() == 4 && words[*index].number().is_some_and(is_year))
}

/// A trailing group must be the last non-ID word, joined by a dash.
fn release_group<'a>(name: &'a str, words: &[Word]) -> Option<&'a str> {
    let last = words.last()?;
    let before = last.gap.strip_suffix('-')?;
    let word = last.text.as_str();
    let plausible = words.len() > 1
        && !last.in_tag
        && !before.ends_with(' ')
        && (2..=20).contains(&word.len())
        && word.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && !word.bytes().all(|byte| byte.is_ascii_digit());
    let taken = is_technical(word)
        || is_audio_qualifier(word)
        || subtitle_marker(word)
        || matches!(word, "dl" | "rip" | "ray" | "0ch" | "1ch")
        || season_and_episodes(word).is_some()
        || season_word(word).is_some()
        || after_letter(word, "e").is_some();
    (plausible && !taken).then(|| &name[last.span.clone()])
}

/// Look for the first paired tag after removing IDs. Keep the spelling and
/// punctuation of a multiword group such as [Erai-raws].
fn leading_group<'a>(name: &'a str, words: &mut Vec<Word>) -> Option<&'a str> {
    let first = words.first()?;
    if first.tag_words == 0 {
        return None;
    }
    let open = first
        .gap
        .chars()
        .rev()
        .find(|&c| closing_bracket(c).is_some())?;
    let start = name[..first.span.start].rfind(open)? + open.len_utf8();
    let (group, title) = name[start..].split_once(closing_bracket(open)?)?;
    if (open != '[' && title.starts_with(char::is_alphanumeric))
        || group.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let end = name.len() - title.len();
    let count = words.partition_point(|w| w.span.start < end);
    if count == words.len() {
        return None;
    }
    words.drain(..count);
    Some(group.trim())
}

pub fn parse(name: &str) -> ParsedRelease {
    parse_for_episode(name, None)
}

/// Parses a release name while skipping a known catalogue episode title right
/// after the episode marker so episode prose never poses as a release tag.
pub fn parse_for_episode(name: &str, episode_title: Option<&str>) -> ParsedRelease {
    parse_with(name, Titles::Episode(episode_title), false)
}

#[derive(Clone, Copy)]
enum Titles<'a> {
    Episode(Option<&'a str>),
    Catalogue(&'a Target),
}

pub(crate) fn parse_for_target(name: &str, target: &Target) -> ParsedRelease {
    parse_with(
        name,
        Titles::Catalogue(target),
        target.codes_are_subtitles(),
    )
}

fn parse_with(name: &str, titles: Titles<'_>, codes_are_subtitles: bool) -> ParsedRelease {
    let normalized = normalize(without_extension(name.trim()));
    let name = normalized.as_str();
    let (ids, mut tokens) = extract_ids(words(name));
    let group = leading_group(name, &mut tokens);
    let parsed = parse_words(name, group, (ids, tokens), titles, codes_are_subtitles);
    if group.is_none() {
        return parsed;
    }
    // The brackets may belong to the catalogue title itself, as in [REC] 2.
    let full = || {
        parse_words(
            name,
            None,
            extract_ids(words(name)),
            titles,
            codes_are_subtitles,
        )
    };
    if let Titles::Catalogue(target) = titles {
        if !target.matches_title(&parsed) {
            let full = full();
            if target.matches_title(&full) {
                return full;
            }
        }
    } else if parsed.episode_spec == EpisodeSpec::Movie
        && parsed.year.is_none()
        && let [word] = parsed.title_tokens.as_slice()
        && digits(word).is_some_and(is_year)
    {
        // Without a catalogue, keep the title in `[REC].2007`.
        return full();
    }
    parsed
}

fn is_article(word: &str) -> bool {
    matches!(word, "the" | "a" | "an")
}

fn is_part_number(word: &str) -> bool {
    const ROMAN: [&str; 10] = ["i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x"];
    const WRITTEN: [&str; 10] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    digits(word).is_some() || ROMAN.contains(&word) || WRITTEN.contains(&word)
}

fn without_part(title: &[Word], parenthesized: bool) -> &[Word] {
    match title {
        [stem @ .., part, n] if part.text == "part" && is_part_number(&n.text) => stem,
        [stem @ .., n] if parenthesized && is_part_number(&n.text) => stem,
        _ => title,
    }
}

// Restore a comma article before making the shorter spellings. It can
// follow the part label ("German Part I, The") or precede it ("German, The Part I").
fn episode_forms<'a>(title: &'a mut Vec<Word>, parenthesized: bool, forms: &mut Vec<&'a [Word]>) {
    let inverted = |word: &Word| word.gap.contains(',') && is_article(&word.text);
    if title.last().is_some_and(inverted) {
        title.rotate_right(1);
    }
    let mut stem_len = without_part(title, parenthesized).len();
    if stem_len < title.len() && title[..stem_len].last().is_some_and(inverted) {
        title[..stem_len].rotate_right(1);
    }
    // A release may also supply "The" when the catalogue omits it.
    if stem_len > 0 && !is_article(&title[0].text) {
        title.insert(0, Word::new("the", String::new(), 0));
        stem_len += 1;
    }
    let mut add = |form: &'a [Word]| {
        if let [first, rest @ ..] = form {
            forms.push(form);
            if is_article(&first.text) && !rest.is_empty() {
                forms.push(rest);
            }
        }
    };
    add(title);
    if stem_len < title.len() {
        add(&title[..stem_len]);
    }
}

// Prefer the longest spelling across all forms so the first GERMAN in
// GERMAN.The.German remains an audio tag.
fn episode_span(release: &[Word], title: &str) -> Option<std::ops::Range<usize>> {
    let title = normalize(title.trim_end());
    let mut raw = words(&title);
    let mut expanded = title
        .contains('&')
        .then(|| words(&title.replace('&', " and ")));
    let mut forms = Vec::new();
    for catalogue in expanded.iter_mut().chain([&mut raw]) {
        episode_forms(catalogue, title.ends_with(')'), &mut forms);
    }
    forms.sort_by_key(|form| std::cmp::Reverse(form.len()));
    for form in forms {
        if let Some(start) = release
            .windows(form.len())
            .position(|window| window.iter().zip(form).all(|(a, b)| a.text == b.text))
        {
            return Some(start..start + form.len());
        }
    }
    None
}

fn parse_words(
    name: &str,
    leading: Option<&str>,
    (ids, tokens): (ParsedRelease, Vec<Word>),
    titles: Titles<'_>,
    codes_are_subtitles: bool,
) -> ParsedRelease {
    let mut layout = structure(name, leading, ids, tokens);
    layout.mask_catalogue(titles);
    layout.read_metadata(leading, codes_are_subtitles);
    layout.parsed.is_sample = layout.has_clip(name, leading);
    layout.parsed
}

// Phase 1. Remove the entire identifier, including its numeric value, before
// looking for years, episode numbers or technical boundaries.
fn extract_ids(tokens: Vec<Word>) -> (ParsedRelease, Vec<Word>) {
    let mut parsed = ParsedRelease::default();
    let mut remaining = Vec::with_capacity(tokens.len());
    let mut input = tokens.into_iter();
    while !input.as_slice().is_empty() {
        let Some((id, count)) = provider_id(input.as_slice()) else {
            remaining.extend(input.next());
            continue;
        };
        input.nth(count - 1);
        match id {
            Known::Tmdb(id) => {
                parsed.conflicting_ids |= parsed.ids.tmdb.replace(id).is_some_and(|old| old != id)
            }
            Known::Tvdb(id) => {
                parsed.conflicting_ids |= parsed.ids.tvdb.replace(id).is_some_and(|old| old != id)
            }
            Known::Imdb(id) => {
                let old = parsed.ids.imdb_number();
                parsed.ids.imdb = Some(id);
                parsed.conflicting_ids |= old.is_some() && old != parsed.ids.imdb_number();
            }
        }
    }
    (parsed, remaining)
}

struct Layout {
    parsed: ParsedRelease,
    words: Vec<Word>,
    title_end: usize,
    metadata: Range<usize>,
    matched_title: bool,
    known_episode: bool,
    matched_episode: bool,
}

fn structure(name: &str, leading: Option<&str>, ids: ParsedRelease, tokens: Vec<Word>) -> Layout {
    let words = tokens.as_slice();
    let trailing = release_group(name, words);
    let end = words.len() - usize::from(trailing.is_some());
    let release_group = trailing.or(leading).map(str::to_owned);
    let tech_marks = technical(words, end);
    let marker = find_marker(words, &tech_marks);
    let first_technical = (1..words.len())
        .find(|&index| words[index].is_technical())
        .unwrap_or(words.len());

    // The last year before the technical part. `Blade.Runner.2049.2017` has two.
    let limit = marker
        .as_ref()
        .map_or(first_technical, |marker| marker.start.min(first_technical));
    let is_daily = matches!(
        marker.as_ref().map(|marker| &marker.spec),
        Some(EpisodeSpec::Daily { .. })
    );
    let before = find_year(words, 1, limit);
    let after = marker
        .as_ref()
        .filter(|_| before.is_none() && !is_daily)
        .and_then(|marker| find_year(words, marker.end, words.len()))
        .or_else(|| {
            (before.is_none() && marker.is_none())
                .then(|| find_year(words, first_technical, words.len()))
                .flatten()
        });
    let year_at = before.or(after);

    let soft_technical = (1..words.len())
        .find(|index| tech_marks[*index])
        .unwrap_or(words.len());
    let title_end = match (before, &marker) {
        (Some(year), _) => year,
        (None, Some(marker)) => marker.start,
        (None, None) => soft_technical,
    };
    let before_year = before.unwrap_or_else(|| {
        let year = after.unwrap_or(words.len());
        year.min(first_technical).min(soft_technical).max(title_end)
    });
    let tail_start = marker
        .as_ref()
        .map_or(title_end, |marker| marker.end.max(title_end));
    let take = |end: usize| words[..end].iter().map(|word| word.text.clone()).collect();

    let parsed = ParsedRelease {
        title_tokens: take(title_end),
        anime_release: leading.is_some()
            && words.iter().any(|word| {
                word.tag_words == 1
                    && word.text.len() == 8
                    && word.text.bytes().all(|b| b.is_ascii_hexdigit())
            }),
        words_before_year: take(before_year),
        year: year_at
            .and_then(|index| words[index].number())
            .and_then(|year| u16::try_from(year).ok()),
        year_follows_episode: before.is_none() && after.is_some() && marker.is_some(),
        release_group,
        explicit_episode: marker.as_ref().is_some_and(|m| match m.spec {
            EpisodeSpec::AbsoluteEpisode(_) => words[m.start].number().is_none(),
            EpisodeSpec::SeasonPack { .. } => !is_season_name(&words[m.start].text),
            _ => true,
        }),
        episode_spec: marker.map(|marker| marker.spec).unwrap_or_default(),
        ..ids
    };
    Layout {
        parsed,
        words: tokens,
        title_end,
        metadata: tail_start.min(end)..end,
        matched_title: false,
        known_episode: false,
        matched_episode: false,
    }
}

// A masked word is an opaque separator. It cannot qualify a neighbour,
// connect two unrelated tags, or contribute its spelling to a later phase.
fn mask_title(words: &mut [Word]) {
    for word in words {
        *word = Word {
            role: Role::CatalogueTitle,
            ..Word::new("", String::new(), 0)
        };
    }
}

impl Layout {
    // Phase 2. Preserve the identity in ParsedRelease and erase the matching
    // spans in the stream used by all subsequent classifiers.
    fn mask_catalogue(&mut self, titles: Titles<'_>) {
        let episode = match titles {
            Titles::Episode(title) => title,
            Titles::Catalogue(target) => {
                self.matched_title = target.matches_title(&self.parsed);
                if self.matched_title && self.words.len() > 1 {
                    mask_title(&mut self.words[..self.title_end]);
                }
                target.episode_title_for(&self.parsed.episode_spec)
            }
        };
        if self.parsed.episode_spec == EpisodeSpec::Movie {
            return;
        }
        let Some(title) = episode else { return };
        self.known_episode = true;
        let tail = &mut self.words[self.metadata.clone()];
        let boundary = media_boundary(tail);
        let Some(span) = episode_span(tail, title) else {
            return;
        };
        // A single language may be an explicitly labelled track or part of
        // a translated title. Resolve that ambiguity before committing a mask.
        if span.len() == 1
            && release_language(tail, span.start, tail.len()).is_some()
            && (span.start >= boundary
                || tail[span.start].tag_words > 0
                || audio_bound(tail, span.start)
                || (0..boundary).any(|i| !metadata_word(tail, i) && tail[i].text != "special"))
        {
            return;
        }
        mask_title(&mut tail[span]);
        self.matched_episode = true;
    }

    // Phase 3. Only the unmasked tail can describe tracks and quality.
    fn read_metadata(&mut self, leading: Option<&str>, codes_are_subtitles: bool) {
        let words = &self.words[self.metadata.clone()];
        let parsed = &mut self.parsed;
        let start = if parsed.episode_spec == EpisodeSpec::Movie {
            0
        } else {
            language_suffix(words, self.known_episode, self.matched_episode, parsed)
        };
        let subtitles = read_tracks(parsed, words, start, codes_are_subtitles);
        read_quality(parsed, words);
        let raw = parsed
            .release_group
            .as_deref()
            .into_iter()
            .chain(leading)
            .any(|group| matches!(fold(group).as_str(), "raw" | "raws"))
            || words
                .iter()
                .any(|word| matches!(word.text.as_str(), "raw" | "raws"));
        parsed.is_unsubbed_raw =
            raw && !subtitles && !parsed.is_dual_audio && !parsed.languages.contains(&"en");
    }

    // Phase 4. Groups count for clips even though they never describe tracks.
    fn has_clip(&self, name: &str, leading: Option<&str>) -> bool {
        if is_site(name, &self.words)
            || leading.is_some_and(|group| title_words(group).iter().any(|w| clip_word(w)))
        {
            return true;
        }
        let mut in_specs = false;
        for (i, word) in self.words.iter().enumerate() {
            if clip_word(&word.text)
                && (self.matched_title
                    || self.known_episode
                    || sample_word(&word.text)
                    || match self.parsed.episode_spec {
                        EpisodeSpec::SingleEpisode { .. } | EpisodeSpec::MultiEpisode { .. } => {
                            i == self.metadata.start || in_specs
                        }
                        _ => i >= self.title_end || i + 1 == self.words.len(),
                    })
            {
                return true;
            }
            in_specs |= i >= self.metadata.start && word.is_technical();
        }
        false
    }
}

fn media_boundary(words: &[Word]) -> usize {
    (0..words.len())
        .find(|&i| is_media_spec(words, i, words.len()))
        .unwrap_or(words.len())
}

fn metadata_word(words: &[Word], i: usize) -> bool {
    let word = words[i].text.as_str();
    words[i].is_technical()
        || is_technical_in_company(word)
        || is_audio_qualifier(word)
        || AUDIO.contextual.contains(&word)
        || locale_region(words, i, words.len())
        || release_language(words, i, words.len()).is_some()
}

fn has_lowercase_prose(words: &[Word]) -> bool {
    words.iter().any(|w| {
        !w.in_tag
            && !w.scene_case
            && !w.uppercase
            && w.text.bytes().any(|b| b.is_ascii_alphabetic())
    })
}

fn language_suffix(
    words: &[Word],
    known: bool,
    matched: bool,
    parsed: &mut ParsedRelease,
) -> usize {
    let media_start = media_boundary(words);
    let suffix = (0..media_start)
        .rfind(|&i| {
            let word = words[i].text.as_str();
            !(words[i].role == Role::CatalogueTitle
                || metadata_word(words, i)
                || (matched && word == "special"))
        })
        .map_or(0, |i| i + 1);
    if suffix == 0 || matched {
        suffix
    } else {
        // Without a title match, distinguish explicit scene syntax from
        // ambiguous prose such as "Learning Italian".
        let lowercase_prose = has_lowercase_prose(&words[..suffix]);
        (suffix..media_start)
            .find(|&i| {
                let word = &words[i];
                let explicit = (word.scene_case && lowercase_prose)
                    || word.tag_words > 0
                    || is_audio_qualifier(&word.text)
                    || words
                        .get(i + 1)
                        .is_some_and(|n| is_audio_qualifier(&n.text));
                if !explicit
                    && (known || parsed.languages.is_empty())
                    && parsed.possible_dub.is_none()
                    && !subtitle_bound(words, i)
                {
                    parsed.possible_dub = release_language(words, i, words.len());
                }
                explicit
            })
            .unwrap_or(media_start)
    }
}

fn subtitle_marker(word: &str) -> bool {
    matches!(
        word,
        "sub"
            | "subs"
            | "subtitle"
            | "subtitles"
            | "subbed"
            | "multisub"
            | "multisubs"
            | "multisubtitles"
    )
}

// Delimiters do not change audio binding. The DL in WEB-DL belongs to the source.
fn audio_bound(words: &[Word], index: usize) -> bool {
    let qualifier = |i: usize| {
        words.get(i).is_some_and(|w| {
            is_audio_qualifier(&w.text) && !(w.text == "dl" && i > 0 && words[i - 1].text == "web")
        })
    };
    index.checked_sub(1).is_some_and(qualifier) || qualifier(index + 1)
}

// A label inside the same pair takes precedence over adjacent tags.
// Thus [ENG][DUB][Japanese Subs] names just one audio track.
fn subtitle_bound(words: &[Word], i: usize) -> bool {
    let next = words.get(i + 1);
    if words[i].tag_words > 1 && next.is_some_and(|w| subtitle_marker(&w.text)) {
        return true;
    }
    if audio_bound(words, i) {
        return false;
    }
    next.is_some_and(|w| subtitle_marker(&w.text))
        || (i > 0 && subtitle_marker(&words[i - 1].text) && words[i - 1].tag_words > 1)
}

enum Track {
    Other,
    Subtitle,
    Multiple,
    Code(&'static str),
    Audio(&'static str),
}

fn track(words: &[Word], i: usize, start: usize) -> Track {
    let token = &words[i];
    let word = token.text.as_str();
    let next = words.get(i + 1);
    let sub = next.is_some_and(|w| subtitle_marker(&w.text));
    if subtitle_marker(word) || (matches!(word, "multi" | "multiple" | "dual") && sub) {
        return Track::Subtitle;
    }
    let bound = audio_bound(words, i);
    // Capitals distinguish a leading tag only when the title uses different casing.
    let leading_scene =
        i == 0 && start > 1 && token.scene_case && has_lowercase_prose(&words[1..start]);
    if locale_region(words, i, words.len())
        || !(i >= start || bound || token.tag_words > 0 || leading_scene)
    {
        return Track::Other;
    }
    if matches!(word, "dual" | "multi") || (word == "dl" && (i == 0 || words[i - 1].text != "web"))
    {
        return Track::Multiple;
    }
    let Some(code) = release_language(words, i, words.len()) else {
        return Track::Other;
    };
    if subtitle_bound(words, i) {
        return Track::Subtitle;
    }
    if bound {
        return Track::Audio(code);
    }
    let regional = next.is_some_and(|w| w.gap == "-" && w.text.len() == 2);
    if (2..=3).contains(&word.len()) && token.tag_words == 1 + usize::from(regional) {
        return Track::Code(code);
    }
    Track::Audio(code)
}

fn read_tracks(parsed: &mut ParsedRelease, words: &[Word], start: usize, anime: bool) -> bool {
    let tracks: Vec<_> = (0..words.len())
        .filter(|&i| words[i].role == Role::Unmasked)
        .map(|i| track(words, i, start))
        .collect();
    let fansubs = anime && tracks.iter().any(|tag| matches!(tag, Track::Code("en")));
    let mut subtitles = false;
    for tag in tracks {
        match tag {
            Track::Subtitle => subtitles = true,
            Track::Multiple => parsed.is_dual_audio = true,
            Track::Code(_) if fansubs => subtitles = true,
            Track::Audio(language) | Track::Code(language) => {
                if !parsed.languages.contains(&language) {
                    parsed.languages.push(language);
                }
            }
            Track::Other => {}
        }
    }
    parsed.is_dual_audio |= parsed.languages.len() > 1;
    parsed.foreign_first_dl = parsed
        .languages
        .first()
        .is_some_and(|language| !matches!(*language, "en" | "ja"));
    subtitles
}

fn read_quality(parsed: &mut ParsedRelease, words: &[Word]) {
    let technical = technical(words, words.len());
    let mut wide = false;
    for (index, token) in words.iter().enumerate() {
        let word = token.text.as_str();
        parsed.anime_release |= word == "crunchyroll"
            || word == "cr"
                && words.get(index + 1).is_some_and(|w| w.text == "web")
                && words.get(index + 2).is_some_and(|w| w.text == "dl");
        if !technical[index] {
            continue;
        }
        let next = words.get(index + 1).map(|word| word.text.as_str());
        if matches!(word, "uhd" | "4k") {
            wide = true;
        } else if let Some(found) = resolution(word)
            && parsed.resolution == Resolution::Unknown
        {
            parsed.resolution = found;
        }
        if let Some(source) = source(word, next) {
            parsed.source = better_known(parsed.source, source);
        }
        match (word, next) {
            ("x265" | "h265" | "hevc", _) | ("h" | "x", Some("265"))
                if parsed.codec != Codec::Av1 =>
            {
                parsed.codec = Codec::Hevc
            }
            ("x264" | "h264" | "avc", _) | ("h" | "x", Some("264"))
                if parsed.codec != Codec::Av1 =>
            {
                parsed.codec = Codec::Avc
            }
            ("av1", _) => parsed.codec = Codec::Av1,
            ("dv" | "dovi", _) | ("dolby", Some("vision")) => parsed.hdr = Hdr::DolbyVision,
            ("hdr" | "hdr10" | "hdr10plus" | "hdr10p", _) if parsed.hdr == Hdr::None => {
                parsed.hdr = Hdr::Hdr10;
            }
            _ => {}
        }
    }
    if wide && parsed.resolution == Resolution::Unknown {
        parsed.resolution = Resolution::Uhd2160;
    }
}

fn source(word: &str, next: Option<&str>) -> Option<Source> {
    Some(match (word, next) {
        ("remux" | "bdremux", _) => Source::Remux,
        ("cam" | "camrip" | "hdcam" | "ts" | "telesync" | "hdts" | "tc" | "telecine", _)
        | ("scr" | "screener" | "dvdscr" | "r5", _) => Source::Cam,
        ("bluray" | "bdrip" | "brrip" | "bdmv" | "bd", _) | ("blu", Some("ray")) => Source::Bluray,
        ("webrip", _) | ("web", Some("rip")) => Source::WebRip,
        ("webdl" | "web", _) => Source::WebDl,
        ("hdtv" | "pdtv" | "sdtv", _) => Source::Hdtv,
        _ => return None,
    })
}

/// `BluRay.REMUX` is a remux, and a camera wins over anything it claims to be.
fn better_known(known: Source, found: Source) -> Source {
    match (known, found) {
        (Source::Unknown, found) => found,
        (_, Source::Cam) => Source::Cam,
        (Source::Bluray, Source::Remux) => Source::Remux,
        (known, _) => known,
    }
}

fn sample_word(word: &str) -> bool {
    word.trim_matches(|letter: char| letter.is_ascii_digit()) == "sample"
}

fn clip_word(word: &str) -> bool {
    sample_word(word)
        || matches!(
            word,
            "trailer" | "trailers" | "extras" | "featurette" | "featurettes"
        )
}

// A bare clip word is still a clip at the leaf or below the job folder.
pub(crate) fn is_clip_title_folder(folder: &str, target: &Target) -> bool {
    let name = fold(folder);
    clip_word(&name) && name == fold(&target.title)
}

fn is_site(name: &str, words: &[Word]) -> bool {
    !name.contains(' ')
        && (words.len() == 2 || (words.len() == 3 && words[0].text == "www"))
        && words
            .last()
            .is_some_and(|word| matches!(word.text.as_str(), "com" | "net" | "org" | "info"))
}

/// A standalone clip name, without any catalogue information.
pub fn is_sample(name: &str) -> bool {
    parse(name.rsplit(['/', '\\']).next().unwrap_or(name)).is_sample
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(name: &str) -> String {
        parse(name).title_tokens.join(" ")
    }

    fn spec(name: &str) -> EpisodeSpec {
        parse(name).episode_spec
    }

    fn single(season: u32, episode: u32) -> EpisodeSpec {
        EpisodeSpec::SingleEpisode { season, episode }
    }

    fn multi(season: u32, episodes: &[u32]) -> EpisodeSpec {
        EpisodeSpec::MultiEpisode {
            season,
            episodes: episodes.to_vec(),
        }
    }

    #[test]
    fn a_film_in_full() {
        let parsed =
            parse("The.Long.Road.2019.2160p.UHD.BluRay.REMUX.DV.HDR.HEVC.TrueHD.7.1-GRP.mkv");
        assert_eq!(parsed.title_tokens, ["the", "long", "road"]);
        assert_eq!(parsed.year, Some(2019));
        assert_eq!(parsed.resolution, Resolution::Uhd2160);
        assert_eq!(parsed.source, Source::Remux);
        assert_eq!(parsed.codec, Codec::Hevc);
        assert_eq!(parsed.hdr, Hdr::DolbyVision);
        assert_eq!(parsed.release_group.as_deref(), Some("GRP"));
        assert_eq!(parsed.episode_spec, EpisodeSpec::Movie);
        assert!(!parsed.is_sample && !parsed.foreign_first_dl && !parsed.is_dual_audio);
    }

    #[test]
    fn years_inside_titles() {
        for (name, expected, year) in [
            (
                "Blade.Runner.2049.2017.2160p.BluRay",
                "blade runner 2049",
                2017,
            ),
            (
                "2001.A.Space.Odyssey.1968.1080p",
                "2001 a space odyssey",
                1968,
            ),
            ("1917.2019.1080p.BluRay.x264-GRP", "1917", 2019),
            ("2012.2009.720p", "2012", 2009),
            (
                "Wonder.Woman.1984.2020.IMAX.2160p",
                "wonder woman 1984",
                2020,
            ),
            ("Cam.2018.1080p.NF.WEB-DL", "cam", 2018),
            ("Charlottes.Web.2006.1080p.BluRay", "charlottes web", 2006),
            ("[REC].2007.1080p.BluRay", "rec", 2007),
            ("Movie Name (2010) [1080p]", "movie name", 2010),
        ] {
            assert_eq!(title(name), expected, "{name}");
            assert_eq!(parse(name).year, Some(year), "{name}");
            assert_eq!(spec(name), EpisodeSpec::Movie, "{name}");
        }
        assert_eq!(title("1923.S01E01.1080p.WEB.H264-GRP"), "1923");
        assert_eq!(parse("1923.S01E01.1080p").year, None);
        assert_ne!(parse("Cam.2018.1080p.WEB-DL").source, Source::Cam);
    }

    #[test]
    fn episodes_in_every_spelling() {
        for (name, expected) in [
            ("Show.S01E05.1080p.WEB.H264-GRP", single(1, 5)),
            ("Show S01 E05 720p", single(1, 5)),
            ("Show.1x05.HDTV", single(1, 5)),
            ("Show Season 1 Episode 5 1080p", single(1, 5)),
            ("Show.S2017E05.1080p", single(2017, 5)),
            ("[Group] Show S2 - 05 [1080p]", single(2, 5)),
            ("Show.S01E05v2.1080p", single(1, 5)),
            ("Show.S01E02 - 24 Hours.1080p", single(1, 2)),
            ("Show.S01E01-E03.1080p", multi(1, &[1, 2, 3])),
            ("Show.S01E01-03.1080p", multi(1, &[1, 2, 3])),
            ("Show.S01E01E02.1080p", multi(1, &[1, 2])),
            ("Show.S01E01.E02.1080p", multi(1, &[1, 2])),
            ("Show S01E01 - 03 [1080p]", multi(1, &[1, 2, 3])),
            ("Show S02 01-03 1080p", multi(2, &[1, 2, 3])),
            (
                "Show.S03.1080p.BluRay.x265-GRP",
                EpisodeSpec::SeasonPack { season: 3 },
            ),
            (
                "Show Season 3 Complete 1080p",
                EpisodeSpec::SeasonPack { season: 3 },
            ),
            (
                "Show.S01-S05.1080p",
                EpisodeSpec::MultiSeason { first: 1, last: 5 },
            ),
            (
                "Show Seasons 1-5 1080p",
                EpisodeSpec::MultiSeason { first: 1, last: 5 },
            ),
            (
                "Show.S01.S02.S03.1080p",
                EpisodeSpec::MultiSeason { first: 1, last: 3 },
            ),
            ("[Group] Show - 05 [1080p]", EpisodeSpec::AbsoluteEpisode(5)),
            (
                "[Group] Show - 05v2 (1080p) [ABCD1234]",
                EpisodeSpec::AbsoluteEpisode(5),
            ),
            (
                "Show - 1071 [1080p][HEVC]",
                EpisodeSpec::AbsoluteEpisode(1071),
            ),
            ("Show.E05.1080p", EpisodeSpec::AbsoluteEpisode(5)),
            ("Show Cap.085 720p", EpisodeSpec::AbsoluteEpisode(85)),
            (
                "[Group] Show - 01-12 [1080p]",
                EpisodeSpec::AbsolutePack(1, 12),
            ),
            (
                "[Group] Show 01 ~ 24 [BD 1080p]",
                EpisodeSpec::AbsolutePack(1, 24),
            ),
            ("Show Episode 01-12 1080p", EpisodeSpec::AbsolutePack(1, 12)),
            (
                "Show.2024.03.09.1080p.WEB",
                EpisodeSpec::Daily {
                    year: 2024,
                    month: 3,
                    day: 9,
                },
            ),
        ] {
            assert_eq!(spec(name), expected, "{name}");
            assert_eq!(title(name), "show", "{name}");
        }
        assert_eq!(spec("Movie.2019.1920x1080.x264"), EpisodeSpec::Movie);
        assert_eq!(spec("S01E05.mkv"), single(1, 5));
        assert_eq!(spec("05.mkv"), EpisodeSpec::AbsoluteEpisode(5));
        assert_eq!(spec("05 - The Pilot.mkv"), EpisodeSpec::AbsoluteEpisode(5));
        assert_eq!(
            title("House.of.the.Dragon.S01E01.1080p"),
            "house of the dragon"
        );
    }

    #[test]
    fn only_explicit_language_tags_select_portuguese() {
        for tag in ["DUBLADO", "DUBBED", "DV", "TS"] {
            let parsed = parse(&format!("Movie.2019.{tag}.1080p.WEB-DL"));
            assert!(
                parsed.languages.is_empty() && !parsed.foreign_first_dl,
                "{tag}"
            );
        }
        for tag in [
            "PT-BR",
            "PTBR",
            "PT",
            "POR",
            "PORTUGUESE",
            "PORTUGUES",
            "Português",
            "BRAZILIAN",
        ] {
            let parsed = parse(&format!("Movie.2019.DUBLADO.{tag}.1080p.WEB-DL"));
            assert_eq!(parsed.languages, ["pt"], "{tag}");
            assert!(!parsed.is_dual_audio);
        }
        assert!(
            parse("Show.S01E01.Let.It.Be.1080p.WEB")
                .languages
                .is_empty()
        );
        assert_eq!(parse("Movie.2019.[en].1080p").languages, ["en"]);
        assert_eq!(feed_language("pt-BR").as_deref(), Some("pt"));
        assert_eq!(feed_language("ger").as_deref(), Some("de"));
        assert_eq!(feed_language("fre").as_deref(), Some("fr"));
        assert_eq!(feed_language("Greek").as_deref(), Some("el"));
        assert_eq!(feed_language("DUBLADO"), None);
        assert_eq!(feed_language("The French Connection"), None);
    }

    #[test]
    fn release_languages_do_not_misread_roman_numerals_groups_editions_or_prose() {
        for name in [
            "Black.Sails.S01E02.II.1080p.BluRay.x264-GRP",
            "Black.Sails.S01E03.III.1080p.BluRay.x264-GRP",
            "Black.Sails.S01E06.VI.1080p.BluRay.x264-GRP",
            "Show.S01E01.The.Irish.1080p.WEB-DL-GRP",
            "Show.S01E01.Latin.1080p.WEB-DL-GRP",
            "Show.S01E01.Welsh.1080p.WEB-DL-GRP",
            "Show.S01E01.Zulu.1080p.WEB-DL-GRP",
            "Show.S01E01.1080p.WEB-DL-CAT",
            "Show.S01E01.1080p.WEB-DL-SAN",
            "Show.S01E01.1080p.WEB-DL-TR",
            "Show.S01E01.1080p.WEB-DL-HI",
            "Movie.2024.1080p.BluRay.YTS.AM",
            "Movie.2024.1080p.BluRay.YTS.LT",
            "Movie.2024.SE.1080p.BluRay-GRP",
            "Movie.2024.CE.1080p.BluRay-GRP",
            "Movie.2024.UK.1080p.BluRay-GRP",
            "Movie.2024.SD.1080p.BluRay-GRP",
        ] {
            let parsed = parse(name);
            assert!(
                parsed.languages.is_empty() && !parsed.foreign_first_dl,
                "{name}: got {:?}",
                parsed.languages
            );
        }
        let rocky = parse("Rocky.II.1080p.BluRay.x264-GRP");
        assert_eq!(rocky.title_tokens, ["rocky", "ii"]);
        assert!(rocky.languages.is_empty());

        for (tag, expected) in [
            ("iTA", "it"),
            ("Ita.Eng", "it"),
            ("GREEK", "el"),
            ("GER", "de"),
            ("FRE", "fr"),
            ("LATINO", "es"),
            ("CASTELLANO", "es"),
            ("VFF", "fr"),
            ("VOSTFR", "fr"),
            ("FLEMISH", "nl"),
            ("MANDARIN", "zh"),
            ("CANTONESE", "zh"),
            ("BRAZILIAN", "pt"),
        ] {
            let parsed = parse(&format!("Movie.2024.{tag}.1080p.WEB-DL-GRP"));
            assert_eq!(
                parsed.languages.first().copied(),
                Some(expected),
                "{tag}: got {:?}",
                parsed.languages
            );
            assert!(parsed.foreign_first_dl, "{tag}");
        }
    }

    #[test]
    fn audio_layouts_keep_the_language_in_technical_company() {
        for codec in [
            "DD", "DDP", "AAC", "AC", "EAC", "DTS", "PCM", "LPCM", "FLAC", "OPUS", "MP3", "TRUEHD",
        ] {
            for layout in ["1.0", "2.0", "5.1", "6.1", "7.1"] {
                for gap in ["", "."] {
                    let name =
                        format!("River.2020.GERMAN.FRENCH.{codec}{gap}{layout}.2160p.WEB-DL.x264");
                    assert_eq!(parse(&name).languages, ["de", "fr"], "{name}");
                }
            }
        }
    }

    #[test]
    fn audio_layouts_mark_the_whole_spec_across_separators() {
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
            "E AC 3",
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
        ] {
            for (channels, bass) in [(5, 1), (7, 1), (6, 1), (2, 0), (1, 0)] {
                for gap in [" ", ".", "-", "_", "+"] {
                    for separator in [" ", ".", "-", "_", "+"] {
                        let audio = format!("{codec}{gap}{channels}{separator}{bass}");
                        let tokens = words(&audio);
                        let end = tokens.len();
                        assert!(
                            technical(&tokens, end).into_iter().all(|mark| mark),
                            "{audio}"
                        );
                        assert!((0..end).all(|i| is_media_spec(&tokens, i, end)), "{audio}");
                        for (language, code) in [("GERMAN", "de"), ("FRENCH", "fr")] {
                            let name =
                                format!("River 2020 {language} {audio} 2160p WEB-DL H 265-GRP");
                            let parsed = parse(&name);
                            assert_eq!(parsed.languages, [code], "{name}");
                            assert_eq!(parsed.title_tokens, ["river"], "{name}");
                            assert_eq!(parsed.episode_spec, EpisodeSpec::Movie, "{name}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn joined_codec_components_and_channel_units_form_one_spec() {
        for codec in ["E-AC-3", "E-AC3", "DDP", "DD ", "DTS-HD MA"] {
            for layout in [
                "5.1CH", "5 1ch", "5.1 ch", "5-1", "7+1", "2_0", "6.1", "1.0",
            ] {
                let audio = format!("{codec}{layout}");
                assert!(words(&audio).iter().all(|w| w.audio), "{audio}");
                assert_eq!(title(&format!("River.{audio}.2160p")), "river", "{audio}");
            }
        }
        for name in [
            "River.GERMAN.WEB.DD.2160p",
            "River.GERMAN.DD-GRP",
            "River.S01E01.Pilot.GERMAN.1080p",
            "River.2020.GERMAN.OPUS",
            "River.2020.GERMAN.7-1CH",
            "River.2020.GERMAN.5.1.DD",
        ] {
            assert_eq!(parse(name).languages, ["de"], "{name}");
        }
        for name in ["The.French.Chef.S01E01.1080p", "German.Lesson.2019.1080p"] {
            assert!(parse(name).languages.is_empty(), "{name}");
        }
        for episode in ["French Onion Soup", "The German", "REPACK The German"] {
            for (before, after, expected) in [
                ("", "", vec![]),
                ("GERMAN.Special.", "", vec!["de"]),
                ("", "FRENCH.Special.", vec!["fr"]),
            ] {
                let name = format!(
                    "River.S01E01.{before}{}.{after}DD 5.1CH.2160p-GER",
                    episode.replace(' ', ".")
                );
                assert_eq!(
                    parse_for_episode(&name, Some(episode)).languages,
                    expected,
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn audio_layouts_end_titles_only_with_codec_evidence() {
        assert_eq!(title("2.0 (2018)"), "2 0");
        assert_eq!(title("Toy.Story.DD5.2019"), "toy story");
        for audio in ["DD+", "DD+2", "DD+5", "DD+6", "DD+7", "DDP+5"] {
            let tokens = words(audio);
            assert!(tokens.iter().all(Word::is_technical), "{audio}");
        }
        for (name, expected) in [
            ("AC DC Live", "ac dc live"),
            ("DD.2019", "dd"),
            ("MP3.Mera.Pehla.Pyaar", "mp3 mera pehla pyaar"),
            ("Project.Opus", "project opus"),
            ("Double.Vision.DD.1080p", "double vision dd"),
            ("Hot.Web.DD.1080p", "hot web dd"),
            ("Mad.Max.DD.1080p", "mad max dd"),
        ] {
            assert_eq!(title(name), expected, "{name}");
        }
        for word in ["AC", "DD", "PCM", "EAC", "MP3", "OPUS"] {
            for tail in ["", " 2020", " 1080p", " S01E01"] {
                let name = format!("River {word}{tail}");
                assert_eq!(
                    title(&name),
                    format!("river {}", word.to_lowercase()),
                    "{name}"
                );
            }
        }
        for audio in [
            "DD+",
            "DD 5 1",
            "DD+5 1",
            "AC 2 0",
            "E-AC-3 5 1",
            "DTS-HD 7 1",
        ] {
            let name = format!("Toy Story {audio} 2019");
            assert_eq!(title(&name), "toy story", "{name}");
            assert_eq!(parse(&name).year, Some(2019), "{name}");
            let episode = format!("River S01E01 The German FRENCH {audio} 1080p");
            assert_eq!(
                parse_for_episode(&episode, Some("The German")).languages,
                ["fr"],
                "{episode}"
            );
        }
    }

    #[test]
    fn languages_only_count_after_the_title() {
        let german = parse("Movie.2019.German.DL.1080p.BluRay.x264-GRP");
        assert_eq!(german.languages, ["de"]);
        assert!(german.is_dual_audio && german.foreign_first_dl);
        for name in [
            "FRENCH.DL",
            "ITALIAN.DL",
            "SPANISH.DL",
            "SWEDISH",
            "TRUEFRENCH",
        ] {
            assert!(
                parse(&format!("Movie.2019.{name}.1080p.WEB")).foreign_first_dl,
                "{name}"
            );
        }
        let title = parse("The.French.Dispatch.2021.1080p.WEB-DL.H.264-GRP");
        assert!(title.languages.is_empty() && !title.is_dual_audio);
        assert_eq!((title.source, title.codec), (Source::WebDl, Codec::Avc));
        assert!(
            parse("Show.S01E05.The.German.Lesson.1080p.WEB")
                .languages
                .is_empty()
        );
        let anime = parse("[Group] Show - 05 [Dual Audio][1080p][HEVC]");
        assert!(anime.is_dual_audio && !anime.foreign_first_dl);
        let both = parse("Show.S01E01.JAPANESE.ENGLISH.1080p.BluRay");
        assert!(both.is_dual_audio && !both.foreign_first_dl);
        assert!(!parse("Show.S01E01.MULTi.SUBS.1080p.WEB").is_dual_audio);
    }

    #[test]
    fn samples_and_clips() {
        for name in [
            "Movie.2019.1080p-GRP.sample.mkv",
            "[Sample] Movie 2019 1080p",
            "movie-sample1.mkv",
            "sample.mkv",
            "Movie.2019.Trailer.1080p.mkv",
            "movie-trailer.mp4",
            "Movie.2019.Featurette.mkv",
            "Show.S01.Extras.1080p",
            "rarbg.com.mp4",
            "/downloads/Movie/Sample.mkv",
        ] {
            assert!(is_sample(name), "{name}");
        }
        for name in [
            "Trailer.Park.Boys.S01E01.1080p.mkv",
            "Extras.S01E01.720p.mkv",
            "Show.S01E05.The.Trailer.1080p.mkv",
            "Free.Samples.2012.1080p.mkv",
            "Examples.2012.mkv",
            "Movie.2019.1080p.WEB.H264-GRP.mkv",
        ] {
            assert!(!is_sample(name), "{name}");
        }
    }

    #[test]
    fn quality_words() {
        let parsed = |name: &str| parse(&format!("Movie.2019.{name}"));
        assert_eq!(parsed("1080p.WEB.AV1").codec, Codec::Av1);
        assert_eq!(parsed("HDCAM.x264").source, Source::Cam);
        assert_eq!(parsed("1080p.TS.x264").source, Source::Cam);
        assert_eq!(parsed("1080p.WEBRip.x264").source, Source::WebRip);
        assert_eq!(parsed("1080p.WEB-Rip.x264").source, Source::WebRip);
        assert_eq!(parsed("UHD.BluRay.1080p").resolution, Resolution::Hd1080);
        assert_eq!(parsed("4K.WEB.HDR10").resolution, Resolution::Uhd2160);
        assert_eq!(parsed("576p.DVDRip").resolution, Resolution::Sd480);
        assert_eq!(parsed("2160p.WEB.HDR10.HEVC").hdr, Hdr::Hdr10);
        assert_eq!(parse("Movie.2019.1080p.WEB-DL").release_group, None);
        assert_eq!(
            parse("[Subs] Show - 01 [1080p]").release_group.as_deref(),
            Some("Subs")
        );
    }

    #[test]
    fn paired_tags_include_the_last_word_and_preserve_years_and_ids() {
        for tag in ["[de]", "(de)", "{de}"] {
            assert_eq!(parse(&format!("Show.S01E01.1080p.{tag}")).languages, ["de"]);
        }
        for tag in ["[de)", "(de}", "{de]", "(de"] {
            assert!(
                parse(&format!("Show.S01E01.1080p.{tag}"))
                    .languages
                    .is_empty(),
                "{tag}"
            );
        }
        assert_eq!(title("(Un)well.S01E01.1080p"), "un well");
        assert_eq!(title("{Re}Assignment.2016.1080p"), "re assignment");
        assert_eq!(title("[Group]Show.S01E01.1080p"), "show");
        assert_eq!(title("(500) Days of Summer (2009)"), "500 days of summer");
        for name in [
            "[Group] Show S01E01 [C2EBF1FD]",
            "(Group) Show S01E01 (C2EBF1FD)",
            "{Group} Show S01E01 {C2EBF1FD}",
        ] {
            let parsed = parse(name);
            assert_eq!(parsed.release_group.as_deref(), Some("Group"));
            assert!(parsed.anime_release);
        }
        let film = parse("Featurette (2020) {tmdb-1234} 1080p");
        assert_eq!(film.year, Some(2020));
        assert_eq!(film.ids.tmdb, Some(1234));
        assert_eq!(film.title_tokens, ["featurette"]);
        assert!(film.languages.is_empty());
        let show = parse("HANA-KIMI (2007) {tvdb-1234} S01E01 1080p");
        assert_eq!(show.year, Some(2007));
        assert_eq!(show.ids.tvdb, Some(1234));
        assert_eq!(show.title_tokens, ["hana", "kimi"]);
        assert_eq!(show.episode_spec, single(1, 1));
        assert!(show.languages.is_empty());
    }

    #[test]
    fn leading_ids_are_metadata_even_when_the_number_looks_like_a_year() {
        for (suffix, group) in [("-GRP", Some("GRP")), ("", None)] {
            let parsed = parse(&format!(
                "{{tmdb-83104}} HANA-KIMI.2007.S01E01.Special.Delivery.1080p.WEB-DL{suffix}.mkv"
            ));
            assert_eq!(parsed.ids.tmdb, Some(83104));
            assert_eq!(parsed.title_tokens, ["hana", "kimi"]);
            assert_eq!(parsed.words_before_year, ["hana", "kimi"]);
            assert_eq!(parsed.release_group.as_deref(), group);
        }
        for id in ["tt0133093", "{imdb-133093}"] {
            let parsed = parse(&format!("{id} [tvdb-1999] River.S01E01.1080p"));
            assert_eq!(parsed.ids.imdb_number(), Some(133_093));
            assert_eq!(parsed.ids.tvdb, Some(1999));
            assert_eq!(parsed.year, None);
            assert_eq!(parsed.title_tokens, ["river"]);
        }
    }

    #[test]
    fn fansub_language_codes_only_describe_audio_when_qualified() {
        let tags = parse_with(
            "[Group] Show - 01 [1080p][ENG][POR-BR][SPA-LA][FRE]",
            Titles::Episode(None),
            true,
        );
        assert!(tags.languages.is_empty());
        assert!(!tags.is_dual_audio);
        let web = parse_with(
            "[Group] Show - 01 [1080p WEB-DL][ENG][FRE]",
            Titles::Episode(None),
            true,
        );
        assert!(web.languages.is_empty());
        for tag in [
            "ENG Dub",
            "ENG Dubbed",
            "ENG][DUB",
            "ENG][DUBBED",
            "ENG Audio",
            "Dual-Audio ENG",
            "Dual Audio ENG",
            "ENG-DL",
        ] {
            let name = format!("[Group] Show - 01 [1080p][{tag}][FRE]");
            assert_eq!(
                parse_with(&name, Titles::Episode(None), true).languages,
                ["en", "fr"],
                "{name}"
            );
        }
        assert_eq!(parse("Show.S01E01.1080p.[GER]").languages, ["de"]);
    }

    #[test]
    fn raws_need_subtitles_somebody_can_read() {
        assert!(!parse("[Draws] Show - 05 [1080p]").is_unsubbed_raw);
        assert!(parse("[RAW] Show - 05 [1080p]").is_unsubbed_raw);
        assert!(!parse("[Ohys-Raws] Show - 05 (AT-X 1280x720 x264 AAC)").is_unsubbed_raw);
        assert!(!parse("[Erai-raws] Show - 05 [1080p][Multiple Subtitle]").is_unsubbed_raw);
        assert!(!parse("[Some-Raws] Show - 05 [1080p][Dual Audio]").is_unsubbed_raw);
    }

    #[test]
    fn ids_in_the_name() {
        let parsed = parse("Movie (2019) {tmdb-603} [tt0133093]");
        assert_eq!(parsed.ids.tmdb, Some(603));
        assert_eq!(parsed.ids.imdb_number(), Some(133_093));
        assert_eq!(parse("Show [tvdbid=81189] S01E01").ids.tvdb, Some(81_189));
        assert_eq!(title("Show [tvdbid=81189] S01E01"), "show");
    }

    #[test]
    fn titles_compare_by_letters() {
        let key = |title: &str| title_key(&title_words(title));
        assert_eq!(
            key("Marvel's Agents of S.H.I.E.L.D."),
            key("Marvels Agents of SHIELD")
        );
        assert_eq!(key("Law & Order"), key("Law.and.Order"));
        assert_eq!(key("Amélie"), key("AMELIE"));
        assert_eq!(key("Spider-Man"), key("Spiderman"));
        assert_ne!(key("House"), key("House of the Dragon"));
        assert_ne!(key("進撃の巨人"), key("東京"));
    }

    #[test]
    fn codec_channel_digits_belong_to_the_media_spec_even_before_a_year() {
        let movie = parse("Toy.Story.DD5.2019");
        assert_eq!(movie.title_tokens, ["toy", "story"]);
        assert_eq!(movie.year, Some(2019));

        for codec in AUDIO.standalone.iter().chain(&AUDIO.contextual) {
            for layout in ["2-0", "5 1", "6_1", "7.1"] {
                let name = format!("Movie.{codec}{layout}.2019");
                let tokens = words(&name);
                let end = tokens.len();
                assert_eq!(
                    technical(&tokens, end),
                    [false, true, true, false],
                    "{name}"
                );
                assert!(is_media_spec(&tokens, 1, end), "{name}");
                assert!(is_media_spec(&tokens, 2, end), "{name}");
            }
        }
    }

    #[test]
    fn episode_prose_breaks_the_language_suffix_even_without_an_exact_title() {
        for (name, episode) in [
            ("The.French.Chef.S01E01.French.Onion.Soup.1080p", None),
            ("River.S01E01E02.French.Kiss.1080p.WEB.h264-GRP", None),
            (
                "River.S01E01.French.Kiss.Part.1.1080p.WEB.h264-GRP",
                Some("French Kiss (1)"),
            ),
            (
                "River.S01E01.German.and.Japanese.Food.1080p.WEB.h264-GRP",
                Some("German & Japanese Food"),
            ),
            ("River.S01E01.REPACK.The.German.1080p", Some("The German")),
            ("River.S01E01.French.Onion.Soup-GRP", None),
            ("River.S01E01.French.Onion.Soup.1080p", Some("Soup")),
        ] {
            let parsed = parse_for_episode(name, episode);
            assert!(parsed.languages.is_empty(), "{name}: {parsed:?}");
        }
        for (name, expected) in [
            ("River.2020.GERMAN-GRP", "de"),
            ("River (2020) [German]", "de"),
            ("River.2020.VOSTFR", "fr"),
            ("River.S01E01.GERMAN-GRP", "de"),
            ("River.S01E01.Pilot.GERMAN", "de"),
            ("River.S01E01.Pilot.GERMAN.1080p", "de"),
            ("River.S01E01.GERMAN.DD.5.1.1080p", "de"),
            ("River.S01E01.French.Kiss.GERMAN.WEB.DD-GRP", "de"),
            (
                "River.S01E01.French.Kiss.1080p.GERMAN.Studio.Edition-GRP",
                "de",
            ),
        ] {
            assert_eq!(parse(name).languages, [expected], "{name}");
        }
    }

    #[test]
    fn catalogue_part_numbers_and_articles_preserve_the_longest_span() {
        let release = words("GERMAN.The.German");
        for part in [
            "1", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X", "One", "Two",
            "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten",
        ] {
            for title in [
                format!("The German Part {part}"),
                format!("German Part {part}"),
                format!("German, The (Part {part})"),
                format!("German Part {part}, The"),
                format!("The German ({part})"),
            ] {
                assert_eq!(episode_span(&release, &title), Some(1..3), "{title}");
            }
        }
        for title in [
            "German The",
            "The German One",
            "The German Part XI",
            "The German Part Eleven",
            "",
        ] {
            assert_eq!(episode_span(&words("The.German"), title), None, "{title}");
        }
        for (prose, expected) in [
            ("The.German.and.Italian.Part.IX", 0..6),
            ("The.German.Italian.Part.IX", 0..5),
            ("GERMAN.German.and.Italian", 1..4),
            ("GERMAN.The.German.Italian", 1..4),
        ] {
            assert_eq!(
                episode_span(&words(prose), "German & Italian, The (Part IX)"),
                Some(expected),
                "{prose}"
            );
        }
    }

    #[test]
    fn episode_titles_and_part_labels_are_not_audio_metadata() {
        for article in ["", "The ", "A ", "An "] {
            for suffix in ["", " (1)", " (2)", " (Part 1)", " Part 1"] {
                let title = format!("{article}Learning Italian{suffix}");
                for raw in ["Learning.Italian", "LEARNING.ITALIAN"] {
                    for (dub, expected) in [
                        ("", vec![]),
                        ("GERMAN.", vec!["de"]),
                        ("FRENCH.DD.", vec!["fr"]),
                    ] {
                        let name = format!("Blue.S01E05.{raw}.{dub}1080p.WEB-DL");
                        assert_eq!(
                            parse_for_episode(&name, Some(&title)).languages,
                            expected,
                            "{title}: {name}"
                        );
                    }
                }
            }
        }
        for raw in [
            "Learning.Italian",
            "Speaking.French",
            "The.German",
            "German.Teacher",
            "Spanish.Lessons",
        ] {
            for title in [None, Some("Pilot")] {
                let name = format!("Blue.S01E05.{raw}.1080p.WEB-DL");
                assert!(
                    parse_for_episode(&name, title).languages.is_empty(),
                    "{name}"
                );
            }
        }
        for spec in [
            "GERMAN.1080p",
            "GERMAN.DD.2160p",
            "GERMAN.WEB",
            "GERMAN.MULTI.1080p",
            "GERMAN.DUAL.1080p",
        ] {
            let name = format!("Blue.S01E05.{spec}");
            assert_eq!(
                parse_for_episode(&name, Some("Pilot")).languages,
                ["de"],
                "{name}"
            );
        }
    }

    #[test]
    fn zero_or_one_word_before_the_language_suffix() {
        for (tail, start, languages) in [
            ("GERMAN.1080p", 0, &["de"][..]),
            ("GERMAN.[ENG].1080p", 0, &["de", "en"][..]),
            ("DREAMS.[ENG].1080p", 1, &["en"][..]),
        ] {
            let words = words(tail);
            let mut parsed = ParsedRelease::default();
            let suffix = language_suffix(&words, true, false, &mut parsed);
            assert_eq!(suffix, start, "{tail}");
            read_tracks(&mut parsed, &words, suffix, false);
            assert_eq!(parsed.languages, languages, "{tail}");
        }
    }

    #[test]
    fn codecs_do_not_confirm_a_language_after_unmatched_prose() {
        for tail in [
            "Der.Lehrer.german.AAC",
            "Der.Lehrer.German.AC3",
            "Der.Lehrer.German.EAC3",
            "Der.Lehrer.German.Atmos",
            "DER.LEHRER.GERMAN.DDP5.1",
            "A.LESSON.IN.GERMAN",
        ] {
            let name = format!("Blue.S01E05.{tail}.1080p.WEB-DL");
            for title in [None, Some("Pilot")] {
                let parsed = parse_for_episode(&name, title);
                assert!(parsed.languages.is_empty(), "{name}");
                assert_eq!(parsed.possible_dub, Some("de"), "{name}");
            }
        }
    }

    #[test]
    fn audio_labels_after_unmatched_prose_survive_scene_tags() {
        for (tag, code) in [
            ("German.DL", "de"),
            ("German.Dubbed", "de"),
            ("[German]", "de"),
            ("Audio.german", "de"),
            ("GERMAN.AAC", "de"),
            ("GERMAN.AC3", "de"),
            ("iTALiAN", "it"),
            ("SPANiSH", "es"),
            ("iTA", "it"),
        ] {
            let name = format!("Blue.S01E05.Der.Lehrer.{tag}.1080p.WEB-DL");
            assert_eq!(parse(&name).languages, [code], "{name}");
        }
        for tag in [
            "AMZN", "NF", "ATVP", "DSNP", "HMAX", "HDR", "HDR10", "DV", "INTERNAL", "UNCUT",
            "REPACK", "PROPER", "DD51", "DDP51", "AC3", "AAC",
        ] {
            let name = format!("Alpha.S01E01.Der.Anfang.GERMAN.{tag}.WEB-DL.1080p");
            assert_eq!(parse(&name).languages, ["de"], "{name}");
        }
        for suffix in ["German.Pilot", "Pilot.german"] {
            let name = format!("Alpha.S01E01.{suffix}.1080p");
            assert_eq!(parse_for_episode(&name, Some("Pilot")).languages, ["de"]);
        }
    }

    #[test]
    fn episode_title_repack_and_channel_layout_language_boundaries() {
        // Episode title after REPACK/PROPER is still stripped from the pre-media span.
        let repack = parse_for_episode(
            "River.S01E01.REPACK.The.German.1080p.WEB-DL.x264-GRP",
            Some("The German"),
        );
        assert!(repack.languages.is_empty(), "{repack:?}");
        let proper = parse_for_episode(
            "River.S01E01.PROPER.The.German.1080p.WEB-DL.x264-GRP",
            Some("The German"),
        );
        assert!(proper.languages.is_empty(), "{proper:?}");

        // Explicit foreign tags beside channel counts or audio tokens are caught.
        for name in [
            "River.S01E01.The.German.GERMAN.5.1.1080p.WEB-DL.x264-GRP",
            "River.S01E01.The.German.GER.1080p.WEB-DL.x264-GRP",
            "River.S01E01.GERMAN.The.German.1080p.WEB-DL.x264-GRP",
            "River.S01E01.The.German.GERMAN.DD.5.1.1080p.WEB-DL.x264-GRP",
            "River.S01E01.The.German.GERMAN.DTS-HD.MA.5.1.1080p.WEB-DL.x264-GRP",
            "River.S01E01.The.German.GERMAN.10-bit.1080p.WEB-DL.x264-GRP",
        ] {
            let parsed = parse_for_episode(name, Some("The German"));
            assert_eq!(parsed.languages, vec!["de"], "{name}");
        }

        // A post-spec dub tag is never stripped even if the episode is named after that language.
        let post_spec =
            parse_for_episode("River.S01E01.1080p.WEB-DL.GERMAN.x264-GRP", Some("German"));
        assert_eq!(post_spec.languages, vec!["de"]);

        // Film title `2.0 (2018)` keeps its title intact because 2018 is not technical.
        let film_two_zero = parse("2.0.2018.1080p.BluRay.x264-GRP");
        assert_eq!(film_two_zero.title_tokens, vec!["2", "0"]);
        assert_eq!(film_two_zero.year, Some(2018));

        // Neutral tokens and trailing release groups remain untouched.
        assert!(
            parse("River.S01E01.DUBLADO.1080p.WEB-DL.x264-GRP")
                .languages
                .is_empty()
        );
        assert!(
            parse("River.S01E01.1080p.WEB-DL.x264-GER")
                .languages
                .is_empty()
        );
    }
}
