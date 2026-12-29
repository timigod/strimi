//! What people read about a title's sound and subtitles, and which of them a
//! film starts with. Files name their tracks for the people who made them, so
//! nothing here repeats such a name.

use std::{cmp::Reverse, collections::HashMap};

use serde::Serialize;

use crate::upstream::{MediaSource, MediaStream};

const ENGLISH: &str = "English";

/// Each language by its name, with the codes files use for it.
const LANGUAGES: &[(&str, &[&str])] = &[
    ("Afrikaans", &["afr", "af"]),
    ("Albanian", &["sqi", "alb", "sq"]),
    ("Amharic", &["amh", "am"]),
    ("Arabic", &["ara", "ar", "arb"]),
    ("Armenian", &["hye", "arm", "hy"]),
    ("Assamese", &["asm", "as"]),
    ("Azerbaijani", &["aze", "az"]),
    ("Basque", &["eus", "baq", "eu"]),
    ("Belarusian", &["bel", "be"]),
    ("Bengali", &["ben", "bn"]),
    ("Bosnian", &["bos", "bs"]),
    ("Bulgarian", &["bul", "bg"]),
    ("Burmese", &["mya", "bur", "my"]),
    ("Cantonese", &["yue"]),
    ("Catalan", &["cat", "ca"]),
    ("Chinese", &["zho", "chi", "zh", "cmn", "mandarin"]),
    ("Croatian", &["hrv", "hr", "scr"]),
    ("Czech", &["ces", "cze", "cs"]),
    ("Danish", &["dan", "da"]),
    ("Dutch", &["nld", "dut", "nl", "flemish"]),
    (ENGLISH, &["eng", "en"]),
    ("Estonian", &["est", "et"]),
    ("Filipino", &["fil", "tgl", "tl", "tagalog"]),
    ("Finnish", &["fin", "fi"]),
    ("French", &["fra", "fre", "fr"]),
    ("Galician", &["glg", "gl"]),
    ("Georgian", &["kat", "geo", "ka"]),
    ("German", &["deu", "ger", "de"]),
    ("Greek", &["ell", "gre", "el"]),
    ("Gujarati", &["guj", "gu"]),
    ("Hausa", &["hau", "ha"]),
    ("Hebrew", &["heb", "he", "iw"]),
    ("Hindi", &["hin", "hi"]),
    ("Hungarian", &["hun", "hu"]),
    ("Icelandic", &["isl", "ice", "is"]),
    ("Igbo", &["ibo", "ig"]),
    ("Indonesian", &["ind", "id"]),
    ("Irish", &["gle", "ga"]),
    ("Italian", &["ita", "it"]),
    ("Japanese", &["jpn", "ja", "jp"]),
    ("Kannada", &["kan", "kn"]),
    ("Kazakh", &["kaz", "kk"]),
    ("Khmer", &["khm", "km"]),
    ("Korean", &["kor", "ko"]),
    ("Kurdish", &["kur", "ku"]),
    ("Lao", &["lao", "lo"]),
    ("Latin", &["lat", "la"]),
    ("Latvian", &["lav", "lv"]),
    ("Lithuanian", &["lit", "lt"]),
    ("Macedonian", &["mkd", "mac", "mk"]),
    ("Malay", &["msa", "may", "ms", "zsm"]),
    ("Malayalam", &["mal", "ml"]),
    ("Marathi", &["mar", "mr"]),
    ("Mongolian", &["mon", "mn"]),
    ("Nepali", &["nep", "ne"]),
    ("Norwegian", &["nor", "no", "nob", "nb", "nno", "nn"]),
    ("Persian", &["fas", "per", "fa", "farsi"]),
    ("Polish", &["pol", "pl"]),
    ("Portuguese", &["por", "pt", "pob"]),
    ("Punjabi", &["pan", "pa"]),
    ("Romanian", &["ron", "rum", "ro"]),
    ("Russian", &["rus", "ru"]),
    ("Serbian", &["srp", "sr", "scc"]),
    ("Sinhala", &["sin", "si"]),
    ("Slovak", &["slk", "slo", "sk"]),
    ("Slovenian", &["slv", "sl"]),
    ("Somali", &["som", "so"]),
    ("Spanish", &["spa", "es", "castilian"]),
    ("Swahili", &["swa", "sw"]),
    ("Swedish", &["swe", "sv"]),
    ("Tamil", &["tam", "ta"]),
    ("Telugu", &["tel", "te"]),
    ("Thai", &["tha", "th"]),
    ("Tibetan", &["bod", "tib", "bo"]),
    ("Turkish", &["tur", "tr"]),
    ("Ukrainian", &["ukr", "uk"]),
    ("Urdu", &["urd", "ur"]),
    ("Uzbek", &["uzb", "uz"]),
    ("Vietnamese", &["vie", "vi"]),
    ("Welsh", &["cym", "wel", "cy"]),
    ("Yoruba", &["yor", "yo"]),
    ("Zulu", &["zul", "zu"]),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SubtitleKind {
    Text,
    Styled,
    Image,
}

/// What a subtitle track is for, in the order that people look for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Purpose {
    Everything,
    /// Only what the sound does not say: signs, songs and foreign lines.
    Signs,
    HardOfHearing,
    Commentary,
}

pub struct Subtitle<'a> {
    pub stream: &'a MediaStream,
    pub kind: SubtitleKind,
    pub label: String,
    pub is_default: bool,
    language: Option<String>,
    purpose: Purpose,
}

/// The sound a film starts with. Files often mark the dub of whoever made them,
/// so English comes first where there is any. A track that describes the picture
/// only plays by itself when no other tells the film, and commentary comes last.
pub fn default_audio(source: &MediaSource) -> Option<i32> {
    let marked = source.default_audio_stream_index;
    let all: Vec<_> = audio(&source.media_streams).collect();
    let (described, films): (Vec<_>, Vec<_>) = all
        .iter()
        .copied()
        .filter(|one| !commentary(one))
        .partition(|one| description(one));
    let english: Vec<_> = films
        .iter()
        .copied()
        .filter(|one| language(one).as_deref() == Some(ENGLISH))
        .collect();
    let best = |of: &[&MediaStream]| {
        of.iter()
            .find(|one| Some(one.index) == marked)
            .or_else(|| of.iter().find(|one| marked_default(one)))
            .or(of.first())
            .map(|one| one.index)
    };
    best(&english)
        .or_else(|| best(&films))
        .or_else(|| best(&described))
        .or_else(|| best(&all))
        .or(marked)
}

/// Every sound track with its name, in the order of the file.
pub fn audio_tracks(streams: &[MediaStream]) -> Vec<(&MediaStream, String)> {
    let mut number = numbering();
    audio(streams)
        .enumerate()
        .map(|(at, stream)| {
            let name = language(stream).unwrap_or_else(|| format!("Audio {}", at + 1));
            let detail = if commentary(stream) {
                Some("Commentary".to_owned())
            } else if description(stream) {
                Some("Audio description".to_owned())
            } else {
                channels(stream)
            };
            let label = [Some(name), detail].into_iter().flatten();
            (stream, number(label.collect::<Vec<_>>().join(", ")))
        })
        .collect()
}

/// Every subtitle track that can be shown, English first. At most one is marked
/// to be on from the start, and it is always an English one.
pub fn subtitle_tracks(streams: &[MediaStream], audio_index: Option<i32>) -> Vec<Subtitle<'_>> {
    let mut tracks: Vec<_> = streams
        .iter()
        .filter(|stream| stream.kind == "Subtitle")
        .filter_map(|stream| {
            Some(Subtitle {
                stream,
                kind: subtitle_kind(stream.codec.as_deref()?)?,
                label: String::new(),
                is_default: false,
                language: language(stream),
                purpose: purpose(stream),
            })
        })
        .collect();
    tracks.sort_by_cached_key(|track| {
        let name = track.language.clone();
        let place = match (track.purpose, track.kind) {
            (Purpose::Commentary, _) => 5,
            (_, SubtitleKind::Image) => 4,
            (Purpose::HardOfHearing, _) => 3,
            (Purpose::Signs, _) => 2,
            (Purpose::Everything, SubtitleKind::Styled) => 1,
            (Purpose::Everything, SubtitleKind::Text) => 0,
        };
        (
            name.as_deref() != Some(ENGLISH),
            name.is_none(),
            name,
            place,
            track.purpose,
            Reverse(marked_default(track.stream)),
        )
    });

    let spoken = audio(streams)
        .find(|stream| Some(stream.index) == audio_index)
        .and_then(language);
    let first = default_subtitle(&tracks, spoken.as_deref());
    let plain: Vec<_> = tracks
        .iter()
        .filter(|track| track.kind == SubtitleKind::Text)
        .map(|track| track.language.clone())
        .collect();
    let mut number = numbering();
    let mut unnamed = 0;
    for track in &mut tracks {
        let name = track.language.clone().unwrap_or_else(|| {
            unnamed += 1;
            format!("Subtitles {unnamed}")
        });
        let purpose = match track.purpose {
            Purpose::Everything => None,
            Purpose::Signs => Some("Signs"),
            Purpose::HardOfHearing => Some("SDH"),
            Purpose::Commentary => Some("Commentary"),
        };
        let look = match track.kind {
            SubtitleKind::Image => Some("Picture"),
            SubtitleKind::Styled if plain.contains(&track.language) => Some("Styled"),
            _ => None,
        };
        let label = [Some(name.as_str()), purpose, look].into_iter().flatten();
        track.label = number(label.collect::<Vec<_>>().join(", "));
        track.is_default = Some(track.stream.index) == first;
    }
    tracks
}

/// Foreign sound gets the whole film in English. English sound gets only the
/// signs. An unknown language never forces dialogue subtitles.
fn default_subtitle(tracks: &[Subtitle], spoken: Option<&str>) -> Option<i32> {
    let english = || {
        tracks.iter().filter(|track| {
            track.language.as_deref() == Some(ENGLISH) && track.purpose != Purpose::Commentary
        })
    };
    if spoken.is_some_and(|name| name != ENGLISH) {
        return english()
            .min_by_key(|track| {
                let rank = match track.purpose {
                    Purpose::Everything => 0,
                    Purpose::HardOfHearing => 1,
                    Purpose::Signs => 2,
                    Purpose::Commentary => 3,
                };
                (
                    rank,
                    track.kind == SubtitleKind::Image,
                    !marked_default(track.stream),
                )
            })
            .map(|track| track.stream.index);
    }
    let wanted = spoken.map(|name| match name {
        ENGLISH => Purpose::Signs,
        _ => Purpose::Everything,
    });
    english()
        .filter(|track| Some(track.purpose) == wanted)
        // Pictures need a new stream, so words come before them.
        .min_by_key(|track| {
            (
                track.kind == SubtitleKind::Image,
                !marked_default(track.stream),
            )
        })
        .map(|track| track.stream.index)
}

fn subtitle_kind(codec: &str) -> Option<SubtitleKind> {
    match codec.to_ascii_lowercase().as_str() {
        "srt" | "subrip" | "vtt" | "webvtt" | "mov_text" | "text" => Some(SubtitleKind::Text),
        "ass" | "ssa" => Some(SubtitleKind::Styled),
        "pgssub" | "hdmv_pgs_subtitle" | "sup" | "dvdsub" | "dvd_subtitle" | "vobsub"
        | "dvbsub" | "dvb_subtitle" => Some(SubtitleKind::Image),
        _ => None,
    }
}

fn audio(streams: &[MediaStream]) -> impl Iterator<Item = &MediaStream> {
    streams.iter().filter(|stream| stream.kind == "Audio")
}

/// Adds a number to a name that was already given out.
fn numbering() -> impl FnMut(String) -> String {
    let mut given: HashMap<String, u32> = HashMap::new();
    move |label| {
        let count = given.entry(label.clone()).or_default();
        *count += 1;
        match count {
            1 => label,
            _ => format!("{label} ({count})"),
        }
    }
}

fn channels(stream: &MediaStream) -> Option<String> {
    let name = match stream.channels {
        Some(1) => "Mono",
        Some(2) => "Stereo",
        Some(6) => "5.1",
        Some(8) => "7.1",
        _ => {
            // Such as `5.1(side)`.
            let layout = stream.channel_layout.as_deref()?.split('(').next()?.trim();
            match layout.to_ascii_lowercase().as_str() {
                "mono" => "Mono",
                "stereo" => "Stereo",
                _ if layout.contains('.')
                    && layout.split('.').all(|part| {
                        (1..=2).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit())
                    }) =>
                {
                    layout
                }
                _ => return None,
            }
        }
    };
    Some(name.to_owned())
}

fn marked_default(stream: &MediaStream) -> bool {
    stream.is_default || stream.disposition.is_some_and(|d| d.default)
}

fn role(stream: &MediaStream) -> Option<String> {
    let text = stream.role.as_deref()?.trim();
    (!text.is_empty()).then(|| text.to_ascii_lowercase())
}

fn commentary(stream: &MediaStream) -> bool {
    stream.is_commentary
        || stream.disposition.is_some_and(|d| d.comment)
        || role(stream).as_deref() == Some("commentary")
}

fn description(stream: &MediaStream) -> bool {
    stream.is_descriptive
        || stream
            .disposition
            .is_some_and(|d| d.visual_impaired || d.descriptions)
        || matches!(
            role(stream).as_deref(),
            Some("description" | "audio_description" | "visual_impaired")
        )
}

fn purpose(stream: &MediaStream) -> Purpose {
    let disposition = stream.disposition.unwrap_or_default();
    let kind = role(stream);
    if commentary(stream) {
        Purpose::Commentary
    } else if stream.is_forced
        || disposition.forced
        || matches!(kind.as_deref(), Some("signs" | "forced"))
    {
        Purpose::Signs
    } else if stream.is_hearing_impaired
        || disposition.hearing_impaired
        || matches!(kind.as_deref(), Some("sdh" | "hearing_impaired"))
    {
        Purpose::HardOfHearing
    } else {
        Purpose::Everything
    }
}

/// A file-local index only has meaning inside its own source.
pub(crate) fn identity(stream: &MediaStream) -> Option<String> {
    let role = if stream.kind == "Audio" {
        if commentary(stream) {
            "commentary"
        } else if description(stream) {
            "description"
        } else {
            "dialogue"
        }
    } else {
        match purpose(stream) {
            Purpose::Everything => "full",
            Purpose::Signs => "signs",
            Purpose::HardOfHearing => "sdh",
            Purpose::Commentary => "commentary",
        }
    };
    let bitmap = stream.codec.as_deref().and_then(subtitle_kind) == Some(SubtitleKind::Image);
    Some(format!(
        "{}:{}:{role}:{bitmap}",
        stream.kind,
        language(stream)?
    ))
}

pub(crate) fn infer_languages(source: &mut MediaSource, original: Option<&str>) {
    let single = audio(&source.media_streams).count() == 1;
    for stream in &mut source.media_streams {
        if !matches!(stream.kind.as_str(), "Audio" | "Subtitle")
            || !matches!(
                stream
                    .language
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "" | "und" | "mul"
            )
        {
            continue;
        }
        let inferred = language(stream).or_else(|| {
            let original_track =
                stream.is_original || stream.disposition.is_some_and(|d| d.original);
            ((single || original_track) && stream.kind == "Audio")
                .then(|| known(original?))
                .flatten()
                .map(str::to_owned)
        });
        if let Some(name) = inferred
            && let Some((_, codes)) = LANGUAGES.iter().find(|(n, _)| *n == name)
        {
            stream.language = Some(codes[0].to_owned());
        }
    }
}

fn unspecified_code(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "" | "und"
            | "mis"
            | "mul"
            | "zxx"
            | "unknown"
            | "undefined"
            | "undetermined"
            | "multiple languages"
            | "no linguistic content"
            | "uncoded languages"
    )
}

/// The language of a track by its English name.
fn language(stream: &MediaStream) -> Option<String> {
    let code = stream.language.as_deref().unwrap_or_default().trim();
    // The language tag can include a region, as in pt-BR.
    let base = code.split(['-', '_', ' ', '(']).next().unwrap_or_default();
    if unspecified_code(base) {
        // Real Jellyfin sets LocalizedLanguage to "Undetermined" / "Multiple languages" on
        // ISO 639-2 special codes; only accept a known concrete language there.
        let name = stream.localized_language.as_deref()?.trim();
        return known(name).map(str::to_owned);
    }
    known(base)
        .map(str::to_owned)
        .or_else(|| {
            let name = stream.localized_language.as_deref()?.trim();
            known(name)
                .map(str::to_owned)
                .or_else(|| is_name(name).then(|| name.to_owned()))
        })
        .or_else(|| is_name(code).then(|| capitalised(code)))
}

fn known(word: &str) -> Option<&'static str> {
    let word = word.to_ascii_lowercase();
    LANGUAGES
        .iter()
        .find(|(name, codes)| name.eq_ignore_ascii_case(&word) || codes.contains(&word.as_str()))
        .map(|(name, _)| *name)
}

fn is_name(text: &str) -> bool {
    !unspecified_code(text)
        && (4..=30).contains(&text.chars().count())
        && text
            .chars()
            .all(|letter| letter.is_alphabetic() || matches!(letter, ' ' | '(' | ')' | '\'' | '-'))
}

fn capitalised(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn source(marked: Option<i32>, streams: &[Value]) -> MediaSource {
        let streams: Vec<_> = streams
            .iter()
            .enumerate()
            .map(|(at, stream)| {
                let mut stream = stream.clone();
                stream["Index"] = json!(at + 1);
                stream
            })
            .collect();
        let source = json!({ "Id": "src", "DefaultAudioStreamIndex": marked,
            "MediaStreams": streams });
        serde_json::from_value(source).unwrap()
    }

    /// The media server's own way of making a display title: the title, then
    /// whatever else is known.
    fn sound(language: &str, title: &str, channels: i32, rest: &str) -> Value {
        json!({ "Type": "Audio", "Codec": "eac3", "Language": language, "Title": title,
            "DisplayTitle": format!("{title} - {rest}"), "Channels": channels })
    }

    fn words_in(language: &str, codec: &str, title: &str) -> Value {
        json!({ "Type": "Subtitle", "Codec": codec, "Language": language, "Title": title,
            "DisplayTitle": format!("{title} - {}", codec.to_uppercase()) })
    }

    fn with(mut stream: Value, mark: &str) -> Value {
        stream[mark] = json!(true);
        stream
    }

    fn sounds(source: &MediaSource) -> Vec<String> {
        let tracks = audio_tracks(&source.media_streams).into_iter();
        tracks.map(|(_, label)| label).collect()
    }

    /// The labels in order, and the one that is on from the start.
    fn subtitles(source: &MediaSource) -> (Vec<String>, Option<String>) {
        let tracks = subtitle_tracks(&source.media_streams, default_audio(source));
        let on: Vec<_> = tracks.iter().filter(|track| track.is_default).collect();
        assert!(on.len() <= 1);
        let on = on.first().map(|track| track.label.clone());
        (tracks.into_iter().map(|track| track.label).collect(), on)
    }

    #[test]
    fn sound_is_named_by_language_and_channels() {
        let source = source(
            None,
            &[
                sound(
                    "hin",
                    "GTM | TAE - Org \u{939}\u{93f}\u{902}\u{926}\u{940} (CR AAC 2.0 ~ 128Kbps)",
                    2,
                    "Hindi - Stereo - Default",
                ),
                sound("tur", "Turkseed", 6, "Turkish - Dolby Digital Plus"),
                sound("en-US", "Surround 5.1 [GRP]", 6, "English"),
                sound("EN", "GRP", 6, "English"),
                with(
                    sound("english", "Director's Commentary", 2, "English - Stereo"),
                    "IsCommentary",
                ),
                sound("jpn", "", 1, "Japanese - Mono"),
                sound("kor", "", 8, "Korean - 7.1"),
                sound("fre", "", 3, "French - 3 ch"),
            ],
        );
        assert_eq!(
            sounds(&source),
            [
                "Hindi, Stereo",
                "Turkish, 5.1",
                "English, 5.1",
                "English, 5.1 (2)",
                "English, Commentary",
                "Japanese, Mono",
                "Korean, 7.1",
                "French",
            ]
        );
    }

    #[test]
    fn a_layout_stands_in_for_a_channel_count() {
        for (layout, expected) in [
            ("stereo", Some("Stereo")),
            ("mono", Some("Mono")),
            ("5.1(side)", Some("5.1")),
            ("5.1.2", Some("5.1.2")),
            ("downmix", None),
            ("v1.0-GRP", None),
            ("...", None),
            ("", None),
        ] {
            let stream = json!({ "Index": 1, "Type": "Audio", "ChannelLayout": layout });
            let stream: MediaStream = serde_json::from_value(stream).unwrap();
            assert_eq!(channels(&stream).as_deref(), expected, "{layout}");
        }
    }

    #[test]
    fn language_uses_tags_and_localized_names() {
        for (language, localized, expected) in [
            ("deu", "", Some("German")),
            ("ger", "", Some("German")),
            ("de", "", Some("German")),
            ("pt-BR", "Brasil", Some("Portuguese")),
            ("Spanish (Latin America)", "", Some("Spanish")),
            ("tae", "Tariana", Some("Tariana")),
            ("tae", "", None),
            ("klingon", "", Some("Klingon")),
            ("x264-GRP", "", None),
            ("", "English", Some("English")),
            ("", "Undetermined", None),
            ("und", "", None),
            ("und", "Undetermined", None),
            ("und", "English", Some("English")),
            ("mul", "en", Some("English")),
            ("mul", "Multiple languages", None),
            ("zxx", "No linguistic content", None),
            ("mis", "Uncoded languages", None),
            ("unknown", "Unknown", None),
        ] {
            let stream = json!({ "Index": 1, "Type": "Audio", "Language": language,
                "LocalizedLanguage": localized, "Title": "English SDH", "DisplayTitle": "French" });
            let stream: MediaStream = serde_json::from_value(stream).unwrap();
            assert_eq!(super::language(&stream).as_deref(), expected, "{stream:?}");
        }
        let nameless = json!({ "Type": "Audio" });
        let undetermined = json!({ "Type": "Audio", "Language": "und",
            "LocalizedLanguage": "Undetermined", "Channels": 6 });
        let sub_und = json!({ "Type": "Subtitle", "Codec": "srt", "Language": "und",
            "LocalizedLanguage": "Undetermined" });
        let source = source(None, &[nameless.clone(), undetermined, sub_und]);
        assert_eq!(sounds(&source), ["Audio 1", "Audio 2, 5.1"]);
        assert_eq!(subtitles(&source), (vec!["Subtitles 1".into()], None));
    }

    #[test]
    fn every_code_names_one_language() {
        let mut seen = std::collections::HashSet::new();
        for (name, codes) in LANGUAGES {
            for code in *codes {
                assert!(seen.insert(code), "{code} is there twice");
                assert_eq!(known(code), Some(*name));
            }
        }
    }

    #[test]
    fn english_sound_comes_before_a_marked_dub() {
        let turkish = with(
            sound("tur", "Turkseed", 8, "Turkish - Default"),
            "IsDefault",
        );
        let hindi = with(sound("hin", "GTM | TAE", 2, "Hindi - Default"), "IsDefault");
        let japanese = sound("jpn", "", 2, "Japanese");
        let english = sound("eng", "GRP", 6, "English");
        let marked = with(sound("eng", "GRP", 2, "English - Default"), "IsDefault");
        let commentary = with(
            sound("eng", "Commentary", 2, "English - Default"),
            "IsCommentary",
        );
        let korean = sound("kor", "", 2, "Korean");
        for (marked, streams, expected) in [
            (Some(1), vec![&turkish, &english], Some(2)),
            (Some(1), vec![&hindi, &japanese, &english, &marked], Some(4)),
            (None, vec![&japanese, &english], Some(2)),
            // The media server's own choice among English tracks stands.
            (Some(2), vec![&marked, &english], Some(2)),
            // Commentary is never a film's sound while there is another.
            (Some(1), vec![&commentary, &turkish, &english], Some(3)),
            (Some(1), vec![&commentary, &korean], Some(2)),
            (Some(1), vec![&commentary], Some(1)),
            // Without English, what the file says is what plays.
            (Some(1), vec![&korean], Some(1)),
            (Some(2), vec![&hindi, &japanese], Some(2)),
            (None, vec![&japanese, &hindi], Some(2)),
            (None, vec![&korean, &japanese], Some(1)),
            (None, vec![], None),
        ] {
            let streams: Vec<_> = streams.into_iter().cloned().collect();
            let source = source(marked, &streams);
            assert_eq!(default_audio(&source), expected, "{streams:?}");
        }
    }

    #[test]
    fn a_described_track_is_named_and_never_starts_before_an_ordinary_one() {
        let described = with(
            sound("eng", "Audio Description", 2, "English - Stereo"),
            "IsDescriptive",
        );
        let surround = sound("eng", "GRP", 6, "English");
        let stereo = sound("eng", "GRP", 2, "English - Stereo");
        let korean = sound("kor", "", 2, "Korean");
        let commentary = with(
            sound("eng", "Commentary", 2, "English - Default"),
            "IsCommentary",
        );
        for (marked, streams, expected) in [
            (None, vec![&described, &surround], 2),
            (None, vec![&described, &stereo, &surround], 2),
            (Some(1), vec![&described, &surround], 2),
            (None, vec![&described, &korean], 2),
            (Some(1), vec![&commentary, &described], 2),
            (None, vec![&described], 1),
        ] {
            let streams: Vec<_> = streams.into_iter().cloned().collect();
            let source = source(marked, &streams);
            assert_eq!(default_audio(&source), Some(expected), "{streams:?}");
        }
    }

    #[test]
    fn free_text_never_overrides_dialogue_or_captions() {
        for title in ["Full Dialogue", "Full Dialogue + Signs & Songs"] {
            let source = source(
                Some(2),
                &[
                    sound(
                        "eng",
                        "Original English (No Commentary)",
                        2,
                        "English - Audio Description",
                    ),
                    sound("fra", "Dub", 2, "French"),
                    json!({"Type":"Subtitle","Codec":"srt","Language":"eng","Title":title,
                    "IsHearingImpaired":true,"IsForced":false,"IsDefault":false}),
                ],
            );
            assert_eq!(default_audio(&source), Some(1));
            assert_eq!(sounds(&source), ["English, Stereo", "French, Stereo"]);
            assert_eq!(subtitles(&source), (vec!["English, SDH".into()], None));
        }
    }

    #[test]
    fn explicit_roles_and_dispositions_share_the_same_identity() {
        for (metadata, expected) in [
            (json!({"Role":"commentary"}), "Commentary"),
            (json!({"Role":"Commentary"}), "Commentary"),
            (json!({"Disposition":{"Comment":1}}), "Commentary"),
            (json!({"Role":"description"}), "Audio description"),
            (json!({"Role":"Description"}), "Audio description"),
            (json!({"Role":"audio_description"}), "Audio description"),
            (json!({"Role":"Audio_Description"}), "Audio description"),
            (json!({"Role":"visual_impaired"}), "Audio description"),
            (json!({"IsAudioDescription":true}), "Audio description"),
            (json!({"IsVisualImpaired":true}), "Audio description"),
            (json!({"IsVisuallyImpaired":true}), "Audio description"),
            (
                json!({"Disposition":{"visualImpaired":true}}),
                "Audio description",
            ),
            (
                json!({"Disposition":{"VisualImpaired":true}}),
                "Audio description",
            ),
            (
                json!({"disposition":{"descriptions":1}}),
                "Audio description",
            ),
        ] {
            let mut alternate = sound("eng", "", 2, "");
            alternate
                .as_object_mut()
                .unwrap()
                .extend(metadata.as_object().unwrap().clone());
            let source = source(Some(1), &[alternate, sound("eng", "", 2, "")]);
            assert_eq!(sounds(&source)[0], format!("English, {expected}"));
            assert_eq!(default_audio(&source), Some(2));
        }
        for (metadata, purpose, on) in [
            (json!({"Role":"signs"}), "signs", true),
            (json!({"Role":"Signs"}), "signs", true),
            (json!({"Role":"forced"}), "signs", true),
            (json!({"Role":"Forced"}), "signs", true),
            (json!({"Disposition":{"Forced":true}}), "signs", true),
            (json!({"Role":"sdh"}), "sdh", false),
            (json!({"Role":"SDH"}), "sdh", false),
            (json!({"Role":"hearing_impaired"}), "sdh", false),
            (json!({"Role":"Hearing_Impaired"}), "sdh", false),
            (
                json!({"Disposition":{"hearing_impaired":1,"forced":0}}),
                "sdh",
                false,
            ),
            (
                json!({"Disposition":{"hearingImpaired":true}}),
                "sdh",
                false,
            ),
            (
                json!({"Disposition":{"HearingImpaired":true}}),
                "sdh",
                false,
            ),
            (json!({"Role":"full"}), "full", false),
            (json!({"Role":"not_forced"}), "full", false),
        ] {
            let mut sub = words_in("eng", "srt", "Commentary");
            sub.as_object_mut()
                .unwrap()
                .extend(metadata.as_object().unwrap().clone());
            let source = source(None, &[sound("eng", "", 2, ""), sub]);
            assert_eq!(
                identity(&source.media_streams[1]),
                Some(format!("Subtitle:English:{purpose}:false"))
            );
            assert_eq!(subtitles(&source).1.is_some(), on);
        }
    }

    #[test]
    fn subtitles_are_named_plainly_with_english_first() {
        let source = source(
            None,
            &[
                json!({ "Type": "Subtitle", "Codec": "subrip", "Language": "tae",
                    "Title": "TAE", "LocalizedLanguage": "Tariana", "DisplayTitle": "TAE - Tariana - SUBRIP" }),
                words_in("chi", "subrip", "GRP | CHS"),
                words_in("chi", "subrip", "GRP | CHT"),
                words_in("eng", "PGSSUB", "GRP"),
                with(words_in("eng", "PGSSUB", "GRP"), "IsHearingImpaired"),
                with(
                    words_in("eng", "subrip", "English [CC]"),
                    "IsHearingImpaired",
                ),
                with(words_in("eng", "ass", "Signs & Songs [GRP]"), "IsForced"),
                with(words_in("eng", "subrip", "GRP"), "IsForced"),
                words_in("eng", "ass", "GRP Dialogue"),
                words_in("eng", "subrip", "GRP"),
                with(words_in("eng", "subrip", "GRP"), "IsDefault"),
                with(
                    words_in("eng", "subrip", "Commentary by the crew"),
                    "IsCommentary",
                ),
                words_in("ara", "ass", "GRP"),
                json!({ "Type": "Subtitle", "Codec": "subrip" }),
                json!({ "Type": "Subtitle", "Codec": "unheard of", "Language": "eng" }),
            ],
        );
        let tracks = subtitle_tracks(&source.media_streams, None);
        let labels: Vec<_> = tracks
            .iter()
            .map(|track| (track.stream.index, track.label.as_str()))
            .collect();
        assert_eq!(
            labels,
            [
                (11, "English"),
                (10, "English (2)"),
                (9, "English, Styled"),
                (7, "English, Signs, Styled"),
                (8, "English, Signs"),
                (6, "English, SDH"),
                (4, "English, Picture"),
                (5, "English, SDH, Picture"),
                (12, "English, Commentary"),
                (13, "Arabic"),
                (2, "Chinese"),
                (3, "Chinese (2)"),
                (1, "Tariana"),
                (14, "Subtitles 1"),
            ]
        );
    }

    #[test]
    fn foreign_sound_starts_with_the_whole_film_in_english() {
        let japanese = with(sound("jpn", "", 2, "Japanese - Default"), "IsDefault");
        let picture = with(words_in("eng", "PGSSUB", ""), "IsDefault");
        let signs = with(
            with(words_in("eng", "ass", "Signs"), "IsForced"),
            "IsDefault",
        );
        let sdh = with(words_in("eng", "subrip", "SDH"), "IsHearingImpaired");
        let styled = words_in("eng", "ass", "GRP");
        let chinese = with(words_in("chi", "subrip", "CHS"), "IsDefault");
        let on = |subtitles_in: &[&Value]| {
            let mut streams = vec![japanese.clone()];
            streams.extend(subtitles_in.iter().copied().cloned());
            subtitles(&source(Some(1), &streams)).1
        };
        assert_eq!(
            on(&[&chinese, &picture, &signs, &sdh, &styled]).as_deref(),
            Some("English, Styled")
        );
        assert_eq!(
            on(&[&chinese, &picture]).as_deref(),
            Some("English, Picture")
        );
        assert_eq!(on(&[&chinese, &styled]).as_deref(), Some("English"));
        assert_eq!(on(&[&sdh, &signs]).as_deref(), Some("English, SDH"));
        assert_eq!(on(&[&signs]).as_deref(), Some("English, Signs"));
        assert_eq!(on(&[&sdh]).as_deref(), Some("English, SDH"));
        assert_eq!(on(&[&chinese]), None);
    }

    #[test]
    fn english_sound_starts_with_signs_or_nothing() {
        let turkish = with(
            sound("tur", "Turkseed", 8, "Turkish - Default"),
            "IsDefault",
        );
        let english = sound("eng", "GRP", 6, "English");
        let full = words_in("eng", "subrip", "GRP");
        let forced = with(words_in("eng", "subrip", "GRP"), "IsForced");
        let tariana = with(words_in("tae", "subrip", "TAE"), "IsDefault");
        let foreign = with(words_in("tur", "subrip", "Turkseed"), "IsForced");
        let marked = with(full.clone(), "IsDefault");
        let commentary = with(
            with(words_in("eng", "subrip", "Commentary"), "IsCommentary"),
            "IsDefault",
        );
        let on = |subtitles_in: &[&Value]| {
            let mut streams = vec![turkish.clone(), english.clone()];
            streams.extend(subtitles_in.iter().copied().cloned());
            subtitles(&source(Some(1), &streams)).1
        };
        assert_eq!(on(&[&tariana, &foreign, &full]), None);
        assert_eq!(on(&[&tariana, &foreign]), None);
        assert_eq!(
            on(&[&tariana, &marked, &forced]).as_deref(),
            Some("English, Signs")
        );
        assert_eq!(on(&[&tariana, &marked]), None);
        assert_eq!(on(&[&commentary]), None);
    }

    #[test]
    fn sound_in_no_known_language_turns_nothing_on_by_itself() {
        let unknown = json!({ "Type": "Audio" });
        let full = words_in("eng", "subrip", "");
        let forced = with(words_in("eng", "subrip", ""), "IsForced");
        let quiet = source(Some(1), &[unknown.clone(), full.clone(), forced]);
        assert_eq!(subtitles(&quiet).1, None);
        let marked = source(Some(1), &[unknown, with(full, "IsDefault")]);
        assert_eq!(subtitles(&marked).1, None);
    }
}
