//! Bounded structural probe. Read track metadata, container boundaries
//! and timestamps, skipping bulk payload by offset. This does not decode video.
use crate::{Error, Result, languages::language};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::FileExt,
    path::Path,
};
const LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Default)]
struct Probe {
    video: bool,
    dimensions: Option<(u64, u64)>,
    audio: bool,
    tagged_audio: bool,
    wanted_audio: bool,
    original: Option<String>,
    duration: Option<f64>,
}

impl Probe {
    fn is_uhd(&self) -> bool {
        self.dimensions.is_some_and(|(width, height)| {
            width > 0 && ((width >= 3200 && height >= 1200) || height >= 1800)
        })
    }

    fn audio(&mut self, code: &str) {
        self.audio = true;
        if let Some(tag) = language(code) {
            self.tagged_audio = true;
            self.wanted_audio |= tag == self.original.as_deref().unwrap_or("en");
        }
    }
}

pub(crate) fn validate(
    path: &Path,
    target: &crate::scoring::Target,
    episodes: &[crate::types::EpisodeKey],
    require_uhd: bool,
) -> Result<()> {
    let expected = target.episode_map.runtime_for(episodes).map(|seconds| {
        let want = f64::from(seconds);
        if episodes.is_empty() {
            Runtime::Movie(want)
        } else {
            Runtime::Episode(want)
        }
    });
    let original = target.original_language.as_deref().unwrap_or("en");
    probe(
        path,
        expected,
        Some(original),
        target.episode_map.silent,
        require_uhd,
    )
}

/// Identify an unindexed video without imposing import language or audio
/// requirements. An unreadable file cannot prove that a folder is empty.
pub fn contains_video(path: &Path) -> Result<bool> {
    match probe(path, None, None, true, false) {
        Ok(()) => Ok(true),
        Err(Error::NotImportable(_)) => Ok(false),
        Err(error) => Err(error),
    }
}

enum Runtime {
    Movie(f64),
    Episode(f64),
}

impl Runtime {
    fn accepts(self, duration: Option<f64>) -> bool {
        match self {
            Self::Movie(want) => duration.is_some_and(|d| (want * 0.5..=want * 2.5).contains(&d)),
            // Live and fragmented episodes may omit duration or store zero.
            Self::Episode(want) => {
                duration.is_none_or(|d| d == 0.0 || (want * 0.55..=want * 2.2).contains(&d))
            }
        }
    }
}

fn probe(
    path: &Path,
    expected: Option<Runtime>,
    original: Option<&str>,
    silent: bool,
    require_uhd: bool,
) -> Result<()> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut info = Probe {
        original: original.and_then(language),
        ..Probe::default()
    };
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let valid = match ext.as_str() {
        "mkv" | "webm" => matroska(&file, size, &mut info).is_some(),
        "mp4" | "m4v" | "mov" => bmff(&mut file, size, &mut info)?,
        "ts" | "m2ts" => transport(&mut file, size, &mut info)?,
        "avi" => avi::probe(&mut file, size, &mut info)?,
        _ => false,
    };
    if !valid || !info.video {
        return Err(Error::NotImportable("invalid video container".into()));
    }
    if require_uhd && !info.is_uhd() {
        return Err(Error::NotImportable("not uhd resolution".into()));
    }
    if !info.audio && !silent {
        return Err(Error::NotImportable("missing audio".into()));
    }
    if original.is_some() && info.tagged_audio && !info.wanted_audio {
        return Err(Error::NotImportable("missing target language".into()));
    }
    if expected.is_some_and(|want| !want.accepts(info.duration)) {
        return Err(Error::NotImportable("unexpected runtime".into()));
    }
    Ok(())
}

fn vint(bytes: &[u8]) -> Option<(usize, u64)> {
    let len = bytes.first()?.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let mut n = u64::from(bytes[0] & (0xffu16 >> len) as u8);
    for b in &bytes[1..bytes.len().min(len)] {
        n = n * 256 + u64::from(*b)
    }
    (bytes.len() >= len).then_some((len, n))
}

const EBML: u32 = 0x1a45dfa3;
const SEGMENT: u32 = 0x18538067;
const INFO: u32 = 0x1549a966;
const TRACKS: u32 = 0x1654ae6b;
const CLUSTER: u32 = 0x1f43b675;

struct Element {
    id: u32,
    start: u64,
    end: u64,
}

impl Element {
    // Only the ID and size need to be buffered. All offsets are relative
    // to the same file or slice as pos, and bounded by the parent.
    fn parse(bytes: &[u8], pos: u64, limit: u64) -> Option<Self> {
        let width = bytes.first()?.leading_zeros() as usize + 1;
        if width > 4 {
            return None;
        }
        let id = unsigned(bytes.get(..width)?)? as u32;
        if id == (1 << (7 * width + 1)) - 1 {
            return None;
        }
        let (n, size) = vint(bytes.get(width..)?)?;
        let start = pos.checked_add((width + n) as u64)?;
        let end = if size == (1u64 << (7 * n)) - 1 {
            if !matches!(id, SEGMENT | CLUSTER) {
                return None;
            }
            limit
        } else {
            start.checked_add(size)?
        };
        (start <= end && end <= limit && end > pos).then_some(Self { id, start, end })
    }

    fn metadata(&self, file: &File) -> Option<Vec<u8>> {
        let len = self.end - self.start;
        if len > LIMIT {
            return None;
        }
        let mut data = vec![0; len as usize];
        file.read_exact_at(&mut data, self.start).ok()?;
        Some(data)
    }
}

fn fields(data: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    let mut fields = Vec::new();
    let mut pos = 0;
    while pos < data.len() {
        if fields.len() == 4096 {
            return None;
        }
        let e = Element::parse(&data[pos..], pos as u64, data.len() as u64)?;
        pos = e.end as usize;
        fields.push((e.id, &data[e.start as usize..pos]));
    }
    Some(fields)
}

fn field<'a>(fields: &[(u32, &'a [u8])], id: u32) -> Option<&'a [u8]> {
    fields.iter().find(|f| f.0 == id).map(|f| f.1)
}

fn unsigned(data: &[u8]) -> Option<u64> {
    (1..=8)
        .contains(&data.len())
        .then(|| data.iter().fold(0, |n, b| n << 8 | u64::from(*b)))
}

fn tracks(data: &[u8], info: &mut Probe) -> Option<()> {
    for (id, entry) in fields(data)? {
        if id != 0xae {
            continue;
        }
        let track = fields(entry)?;
        let codec = field(&track, 0x86)?;
        match unsigned(field(&track, 0x83)?)? {
            1 if codec.starts_with(b"V_") && !info.video => {
                info.video = true;
                info.dimensions = field(&track, 0xe0).and_then(|video| {
                    let pixels = fields(video)?;
                    Some((
                        unsigned(field(&pixels, 0xb0)?)?,
                        unsigned(field(&pixels, 0xba)?)?,
                    ))
                });
            }
            2 if codec.starts_with(b"A_") => {
                let code = std::str::from_utf8(
                    field(&track, 0x22b59d)
                        .or_else(|| field(&track, 0x22b59c))
                        .unwrap_or(b"und"),
                )
                .ok()?
                .trim_end_matches('\0');
                info.audio(code);
            }
            _ => {}
        }
    }
    Some(())
}

fn timing(data: &[u8], probe: &mut Probe) -> Option<f64> {
    let info = fields(data)?;
    let scale = match field(&info, 0x2ad7b1) {
        Some(raw) => unsigned(raw)? as f64 / 1e9,
        None => 0.001,
    };
    if scale == 0.0 {
        return None;
    }
    if let Some(value) = field(&info, 0x4489) {
        let ticks = match value.len() {
            4 => f32::from_be_bytes(value.try_into().ok()?) as f64,
            8 => f64::from_be_bytes(value.try_into().ok()?),
            _ => return None,
        };
        let duration = ticks * scale;
        if !duration.is_finite() || duration < 0.0 {
            return None;
        }
        probe.duration = Some(duration);
    }
    Some(scale)
}

fn cluster_time(prefix: &[u8], length: u64, first: bool) -> Option<u64> {
    if first && length <= 12 {
        return None;
    }
    let mut pos = 0;
    let mut timestamp = None;
    let mut block = false;
    while pos < prefix.len() as u64 {
        let e = Element::parse(&prefix[pos as usize..], pos, length)?;
        match e.id {
            0xe7 => timestamp = Some(unsigned(prefix.get(e.start as usize..e.end as usize)?)?),
            0xa3 | 0xa0 if e.end - e.start >= 5 => block = true,
            _ => {}
        }
        if timestamp.is_some() && (!first || block) {
            return timestamp;
        }
        pos = e.end;
    }
    None
}

fn matroska(file: &File, size: u64, probe: &mut Probe) -> Option<()> {
    let read = |pos: u64, limit: u64| {
        // One small read normally covers both the header and timestamp.
        let mut buf = [0; 64];
        let len = (limit - pos).min(buf.len() as u64) as usize;
        file.read_exact_at(&mut buf[..len], pos).ok()?;
        Some((Element::parse(&buf[..len], pos, limit)?, buf, len))
    };
    let (header, _, _) = read(0, size)?;
    if header.id != EBML
        || !matches!(
            field(&fields(&header.metadata(file)?)?, 0x4282)?,
            b"matroska" | b"webm"
        )
    {
        return None;
    }
    let (segment, _, _) = read(header.end, size)?;
    if segment.id != SEGMENT {
        return None;
    }
    let mut pos = segment.start;
    let mut scale = None;
    let mut have_tracks = false;
    let mut last = None;
    for _ in 0..500_000 {
        if pos == segment.end {
            break;
        }
        let (e, buf, len) = read(pos, segment.end)?;
        match e.id {
            INFO if scale.is_none() => scale = Some(timing(&e.metadata(file)?, probe)?),
            TRACKS if !have_tracks => {
                tracks(&e.metadata(file)?, probe)?;
                have_tracks = true;
            }
            CLUSTER => {
                let length = e.end - e.start;
                let prefix = &buf[(e.start - pos) as usize..len.min((e.end - pos) as usize)];
                let first = last.is_none();
                let ticks = cluster_time(prefix, length, first).or_else(|| {
                    let mut buf = [0; 4096];
                    let n = length.min(buf.len() as u64) as usize;
                    if n <= prefix.len() {
                        return None;
                    }
                    file.read_exact_at(&mut buf[..n], e.start).ok()?;
                    cluster_time(&buf[..n], length, first)
                })?;
                last = Some(ticks);
            }
            _ => {}
        }
        pos = e.end;
    }
    // Info may follow the clusters. Compare in seconds only after walking
    // the full segment, including the tail of unknown-size segments.
    let last = last? as f64 * scale?;
    (pos == segment.end && have_tracks && probe.duration.is_none_or(|d| last + 60.0 >= d * 0.8))
        .then_some(())
}

// Read only atom headers and fixed-size fields. A long film's sample tables
// can be much larger than the probe budget, before the next audio track.
#[derive(Clone, Copy)]
struct Atom {
    tag: [u8; 4],
    start: u64,
    end: u64,
}
impl Atom {
    fn read<const N: usize>(&self, file: &mut File, offset: u64) -> Result<[u8; N]> {
        if offset.saturating_add(N as u64) > self.end - self.start {
            return Err(Error::NotImportable("short movie atom".into()));
        }
        let mut out = [0; N];
        file.seek(SeekFrom::Start(self.start + offset))?;
        file.read_exact(&mut out)?;
        Ok(out)
    }
    // Consume one whole box at a time. Even a long run of tiny fragments
    // needs only a cursor, and a zero size consumes the rest of the parent.
    fn next_child(&mut self, file: &mut File) -> Result<Option<Self>> {
        if self.start == self.end {
            return Ok(None);
        }
        let head = self.read::<8>(file, 0)?;
        let remaining = self.end - self.start;
        let (size, width) = match u32::from_be_bytes(head[..4].try_into().unwrap()) {
            0 => (remaining, 8),
            1 => (u64::from_be_bytes(self.read(file, 8)?), 16),
            n => (u64::from(n), 8),
        };
        if size < width || size > remaining {
            return Err(Error::NotImportable("invalid movie atom".into()));
        }
        let child = Self {
            tag: head[4..].try_into().unwrap(),
            start: self.start + width,
            end: self.start + size,
        };
        self.start = child.end;
        Ok(Some(child))
    }
    fn find(mut self, file: &mut File, matches: impl Fn(&Self) -> bool) -> Result<Option<Self>> {
        let mut found = None;
        while let Some(child) = self.next_child(file)? {
            if found.is_none() && matches(&child) {
                found = Some(child);
            }
        }
        Ok(found)
    }
    fn child(self, file: &mut File, tag: &[u8; 4]) -> Result<Self> {
        self.find(file, |a| &a.tag == tag)?
            .ok_or_else(|| Error::NotImportable("missing movie atom".into()))
    }
    fn timing(self, file: &mut File) -> Result<(Option<f64>, u64)> {
        let (offset, width) = match self.read::<1>(file, 0)?[0] {
            0 => (12, 4),
            1 => (20, 8),
            _ => return Err(Error::NotImportable("invalid movie header".into())),
        };
        let scale = u32::from_be_bytes(self.read(file, offset)?);
        let ticks = if width == 4 {
            u64::from(u32::from_be_bytes(self.read(file, offset + 4)?))
        } else {
            u64::from_be_bytes(self.read(file, offset + 4)?)
        };
        let known = scale > 0 && ticks > 0 && ticks != u64::MAX && ticks != u64::from(u32::MAX);
        Ok((
            known.then(|| ticks as f64 / f64::from(scale)),
            offset + 4 + width,
        ))
    }
}

fn bmff(file: &mut File, size: u64, info: &mut Probe) -> Result<bool> {
    let root = Atom {
        tag: *b"root",
        start: 0,
        end: size,
    };
    let mut atoms = root;
    let mut movie = None;
    let mut has_data = false;
    let mut first = true;
    while let Some(atom) = atoms.next_child(file)? {
        if first && !matches!(&atom.tag, b"ftyp" | b"moov" | b"wide" | b"free" | b"mdat") {
            return Ok(false);
        }
        first = false;
        match &atom.tag {
            b"moov" if movie.replace(atom).is_some() => return Ok(false),
            b"mdat" => has_data |= atom.end - atom.start > 8,
            _ => {}
        }
    }
    let Some(mut movie) = movie.filter(|_| has_data) else {
        return Ok(false);
    };
    let duration = movie.child(file, b"mvhd")?.timing(file)?.0;
    while let Some(track) = movie.next_child(file)? {
        if &track.tag != b"trak" {
            continue;
        }
        let media = track.child(file, b"mdia")?;
        let handler = media.child(file, b"hdlr")?.read::<4>(file, 8)?;
        let header = media.child(file, b"mdhd")?;
        let (seconds, offset) = header.timing(file)?;
        if matches!(&handler, b"vide" | b"soun") {
            let mut table = media.child(file, b"minf")?.child(file, b"stbl")?;
            let desc = table.child(file, b"stsd")?;
            if u32::from_be_bytes(desc.read(file, 4)?) == 0 || desc.end - desc.start < 16 {
                return Ok(false);
            }
            while let Some(a) = table.next_child(file)? {
                if !matches!(&a.tag, b"stco" | b"co64") {
                    continue;
                }
                let count = u32::from_be_bytes(a.read(file, 4)?);
                if count == 0 {
                    continue;
                }
                let last = u64::from(count - 1);
                let at = if &a.tag == b"stco" {
                    u64::from(u32::from_be_bytes(a.read(file, 8 + last * 4)?))
                } else {
                    u64::from_be_bytes(a.read(file, 8 + last * 8)?)
                };
                if root
                    .find(file, |m| {
                        &m.tag == b"mdat" && (m.start..m.end).contains(&at)
                    })?
                    .is_none()
                {
                    return Ok(false);
                }
            }
            if &handler == b"vide" {
                if !info.video {
                    // Skip the version, flags and entry count. Offsets are
                    // relative to the visual sample entry payload.
                    let entries = Atom {
                        start: desc.start + 8,
                        ..desc
                    };
                    if let Some(entry) = entries.find(file, |_| true)?
                        && matches!(
                            &entry.tag,
                            b"avc1"
                                | b"hvc1"
                                | b"hev1"
                                | b"dvh1"
                                | b"dvhe"
                                | b"mp4v"
                                | b"vp09"
                                | b"av01"
                        )
                        && entry.end - entry.start >= 28
                    {
                        let width = u16::from_be_bytes(entry.read(file, 24)?);
                        let height = u16::from_be_bytes(entry.read(file, 26)?);
                        info.dimensions = Some((width.into(), height.into()));
                    }
                }
                info.video = true;
                info.duration = seconds.or(duration);
            } else {
                // A meaningful extended BCP 47 tag supersedes the legacy field.
                let extended = media.find(file, |a| &a.tag == b"elng")?;
                if let Some(atom) = extended
                    && (5..=260).contains(&(atom.end - atom.start))
                {
                    let mut bytes = vec![0; (atom.end - atom.start - 4) as usize];
                    file.read_exact_at(&mut bytes, atom.start + 4)?;
                    if let Ok(tag) = std::str::from_utf8(&bytes)
                        && let Some(code) = language(tag.trim_end_matches('\0'))
                    {
                        info.audio(&code);
                        continue;
                    }
                }
                let id = u16::from_be_bytes(header.read(file, offset)?) & 0x7fff;
                let packed = [10, 5, 0].map(|shift| ((id >> shift) & 31) as u8 + 96);
                info.audio(match id {
                    0x400..=0x7ffe => std::str::from_utf8(&packed).unwrap(),
                    _ => crate::languages::quicktime(id),
                });
            }
        }
    }
    Ok(true)
}

mod transport;
use transport::transport;

mod avi;

#[cfg(test)]
mod language_tests {
    use super::*;
    use crate::scoring::{Target, Wanted};

    #[test]
    fn iso_codes_and_catalogue_aliases_share_a_canonical_language() {
        for entry in isolang::languages() {
            if let Some(short) = entry.to_639_1() {
                assert_eq!(language(entry.to_639_3()), language(short), "{short}");
            }
        }
        for (canonical, aliases) in [
            ("sq", "alb sqi"),
            ("hy", "arm hye"),
            ("eu", "baq eus"),
            ("my", "bur mya"),
            ("cs", "cze ces"),
            ("nl", "dut nld"),
            ("fr", "fre fra"),
            ("ka", "geo kat"),
            ("de", "ger deu"),
            ("el", "gre ell"),
            ("is", "ice isl"),
            ("mk", "mac mkd"),
            ("mi", "mao mri"),
            ("ro", "rum ron mo mol"),
            ("he", "heb iw"),
            ("yi", "yid ji"),
            ("jv", "jav jw"),
            ("mn", "mon drh"),
            ("sk", "slo slk"),
            ("bo", "tib bod"),
            ("cy", "wel cym"),
            ("sh", "scc srp scr hrv bos hbs cnr"),
            ("zh", "cn chi zho cmn yue wuu nan hak gan hsn lzh zh-CN"),
            ("no", "nor nb nob nn nno"),
            ("tl", "fil tgl"),
            ("ar", "ara arb arz apc ajp"),
            ("ms", "may msa zsm"),
            ("fa", "per fas pes prs drw tnf"),
            ("pt", "por pt-BR PT_br"),
            ("es", "spa es-419"),
            ("en", "eng EN_us"),
        ] {
            for tag in aliases.split_whitespace() {
                assert_eq!(language(tag).as_deref(), Some(canonical), "{tag}");
            }
        }
    }

    #[test]
    fn every_registered_member_passes_only_its_family_with_english_subtitles() {
        use crate::languages::{ISO, MEMBERS, PREFERRED};
        assert_eq!(ISO.len(), 184 + 20);
        assert_eq!(MEMBERS.len(), 444);
        assert_eq!(PREFERRED.len(), 112);
        assert_eq!(
            MEMBERS.iter().filter(|(_, parent)| *parent == "ar").count(),
            28
        );
        for table in [ISO, MEMBERS, PREFERRED] {
            assert!(table.windows(2).all(|rows| rows[0].0 < rows[1].0));
            for &(code, canonical) in table {
                assert_eq!(language(code), language(canonical), "{code}");
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub.mkv");
        let original = include_bytes!("../tests/data/3840x1600-ger-engsub.mkv");
        let at = original
            .windows(7)
            .position(|w| w == b"\x22\xb5\x9c\x83ger")
            .unwrap();
        for &(member, parent) in MEMBERS.iter().chain(PREFERRED) {
            let mut data = original.to_vec();
            // Keep the EBML element size unchanged for two-letter subtags.
            data[at + 4..at + 7].fill(0);
            data[at + 4..at + 4 + member.len()].copy_from_slice(member.as_bytes());
            std::fs::write(&path, data).unwrap();
            probe(&path, None, Some(parent), false, true).unwrap();
            assert!(
                matches!(probe(&path, None, Some("en"), false, true),
                Err(Error::NotImportable(reason)) if reason == "missing target language"),
                "{member}"
            );
        }
    }

    #[test]
    fn explicit_codes_never_fall_back_to_untagged_audio() {
        for tag in [
            "", "a", "123", "z9", "english", "und", "zxx", "mis", "mul", "qaa", "qrs", "qtz",
        ] {
            assert_eq!(language(tag), None, "{tag}");
        }
        for tag in ["zz", "zzz", "qua", "qz", "qt", "ace", "ast", "sai"] {
            assert_eq!(language(tag).as_deref(), Some(tag), "{tag}");
        }
    }

    // Change only the audio language in the 3840x1600 fixtures. The last
    // Matroska fixture has a separate English subtitle track.
    fn fixtures(tag: &str) -> [(&'static str, Vec<u8>); 3] {
        let mut mp4 = include_bytes!("../tests/data/3840x1600.mp4").to_vec();
        let mut plain = include_bytes!("../tests/data/3840x1600.mkv").to_vec();
        let mut sub = include_bytes!("../tests/data/3840x1600-ger-engsub.mkv").to_vec();
        // The second version-zero media header belongs to the audio track.
        let offset = mp4.windows(4).rposition(|w| w == b"mdhd").unwrap() + 24;
        assert_eq!(&mp4[offset..offset + 2], &0x55c4u16.to_be_bytes());
        let packed = tag.bytes().fold(0u16, |n, b| (n << 5) | u16::from(b - 96));
        mp4[offset..offset + 2].copy_from_slice(&packed.to_be_bytes());
        for (data, original) in [(&mut plain, b"und"), (&mut sub, b"ger")] {
            let at = data
                .windows(7)
                .rposition(|w| w.starts_with(b"\x22\xb5\x9c\x83") && &w[4..] == original)
                .unwrap();
            if tag.is_empty() {
                // Replace the language element with an equal-sized EBML Void.
                data[at..at + 7].copy_from_slice(b"\xec\x85\0\0\0\0\0");
            } else {
                data[at + 4..at + 7].copy_from_slice(tag.as_bytes());
            }
        }
        [("film.mp4", mp4), ("film.mkv", plain), ("sub.mkv", sub)]
    }

    fn german_only(name: &str, data: &[u8]) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, data).unwrap();
        assert!(matches!(probe(&path, None, Some("en"), false, false),
            Err(Error::NotImportable(reason)) if reason == "missing target language"));
        probe(&path, None, Some("de"), false, false).unwrap();
    }

    #[test]
    fn fragmented_movies_check_language_duration_and_the_final_box() {
        let [(_, mut bytes), ..] = fixtures("ger");
        for _ in 0..240 {
            bytes.extend_from_slice(b"\0\0\0\x18moof\0\0\0\x10mfhd\0\0\0\0\0\0\0\x01");
            bytes.extend_from_slice(b"\0\0\0\x18mdat");
            bytes.extend_from_slice(&[0; 16]);
        }
        let dir = tempfile::tempdir().unwrap();
        for ext in ["mp4", "mov", "m4v"] {
            let path = dir.path().join(format!("episode.{ext}"));
            std::fs::write(&path, &bytes).unwrap();
            probe(&path, None, Some("de"), false, true).unwrap();
            assert!(matches!(probe(&path, None, Some("ja"), false, true),
                Err(Error::NotImportable(reason)) if reason == "missing target language"));
            assert!(
                probe(
                    &path,
                    Some(Runtime::Episode(1440.0)),
                    Some("de"),
                    false,
                    true
                )
                .is_err()
            );
            for tail in [
                b"\0\0\0\x01free".as_slice(),
                b"\0\0\0\x07free",
                b"\0\0\0\x01free\xff\xff\xff\xff\xff\xff\xff\xff",
            ] {
                std::fs::write(&path, [bytes.as_slice(), tail].concat()).unwrap();
                assert!(!contains_video(&path).unwrap());
            }
            std::fs::write(&path, [bytes.as_slice(), b"\0\0\0\0free"].concat()).unwrap();
            assert!(contains_video(&path).unwrap());
        }
    }

    #[test]
    fn mdhd_padding_does_not_hide_german_audio() {
        let [(name, mut mp4), ..] = fixtures("ger");
        let offset = mp4.windows(4).rposition(|w| w == b"mdhd").unwrap() + 24;
        assert_eq!(&mp4[offset..offset + 2], &0x1cb2u16.to_be_bytes());
        mp4[offset..offset + 2].copy_from_slice(&0x9cb2u16.to_be_bytes());
        german_only(name, &mp4);
    }

    #[test]
    fn hdmv_lpcm_in_m2ts_obeys_the_audio_language_gate() {
        let ts = include_bytes!("../tests/data/ger.ts");
        let mut m2ts = Vec::new();
        // Change the audio stream type in every repeated program map.
        let mut maps = 0;
        for mut packet in ts.as_chunks::<188>().0.iter().copied() {
            if packet[27..33] == *b"\x0a\x04ger\0" {
                assert_eq!(packet[22], 0x03);
                packet[22] = 0x80;
                maps += 1;
            }
            m2ts.extend_from_slice(&[0; 4]);
            m2ts.extend_from_slice(&packet);
        }
        assert_eq!(maps, 4);
        german_only("film.m2ts", &m2ts);
    }

    #[test]
    fn imports_and_uhd_upgrades_require_original_audio_regardless_of_subtitles() {
        let dir = tempfile::tempdir().unwrap();
        let mut target = Target {
            title: "River".into(),
            ids: Default::default(),
            aliases: vec![],
            year: Some(2020),
            country: None,
            original_language: None,
            is_anime: false,
            profile: Default::default(),
            wanted: Wanted::Movie,
            episode_map: Default::default(),
        };
        for (tags, originals) in [
            ("rum ron", "ro"),
            ("per fas pes prs", "fa"),
            ("slo slk", "sk"),
            ("ice isl", "is"),
            ("may msa zsm", "ms"),
            ("ger deu", "de"),
            ("fre fra", "fr"),
            ("chi zho cmn yue", "cn zh"),
            ("nob nno nor", "no"),
            ("fil tgl", "tl"),
            ("jpn", "ja"),
            ("scc srp scr hrv bos cnr", "sr hr bs sh"),
            ("ara arb arz apc", "ar"),
            ("zzz", "zzz"),
            ("eng", "en"),
            ("und zxx mis mul qaa qtz", "*"),
            ("", "*"),
        ] {
            for tag in tags.split(' ') {
                for (file, data) in fixtures(tag) {
                    let path = dir.path().join(file);
                    std::fs::write(&path, data).unwrap();
                    for original in [
                        "en", "ja", "cn", "zh", "no", "tl", "ro", "fa", "sk", "is", "ms", "de",
                        "fr", "sr", "hr", "bs", "sh", "ar", "zzz",
                    ] {
                        target.original_language = Some(original.into());
                        // Packing an empty string writes QuickTime ID 0 (English).
                        // Only Matroska omits the language element in this case.
                        let wanted = if tag.is_empty() && file == "film.mp4" {
                            original == "en"
                        } else {
                            originals == "*" || originals.split_whitespace().any(|o| o == original)
                        };
                        for upgrade in [false, true] {
                            let result = validate(&path, &target, &[], upgrade);
                            let accepted = match result {
                                Ok(()) => true,
                                Err(Error::NotImportable(reason))
                                    if reason == "missing target language" =>
                                {
                                    false
                                }
                                other => panic!("{file} {tag}: {other:?}"),
                            };
                            assert_eq!(
                                accepted, wanted,
                                "{file} {tag} {original} upgrade={upgrade}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn dolby_vision_sample_entries_report_mp4_dimensions() {
    let mut data = include_bytes!("../tests/data/3840x2160.mp4").to_vec();
    let tag = data.windows(4).position(|part| part == b"vp09").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("movie.mp4");
    for codec in [b"dvh1", b"dvhe", b"xxxx"] {
        data[tag..tag + 4].copy_from_slice(codec);
        std::fs::write(&path, &data).unwrap();
        let result = probe(&path, None, Some("en"), false, true);
        assert_eq!(result.is_ok(), codec != b"xxxx", "{codec:?}: {result:?}");
    }
}

#[test]
fn upgrades_require_measured_frame_dimensions() {
    for ext in ["mkv", "mp4"] {
        for (size, uhd) in [
            ("1280x720", false),
            ("1920x1080", false),
            ("3840x1600", true),
            ("3840x2160", true),
        ] {
            let path =
                Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/{size}.{ext}"));
            probe(&path, None, Some("en"), false, false).unwrap();
            let result = probe(&path, None, Some("en"), false, true);
            assert_eq!(result.is_ok(), uhd, "{size}.{ext}: {result:?}");
        }
    }
    for (dimensions, uhd) in [
        (None, false),
        (Some((3199, 1799)), false),
        (Some((3840, 1080)), false),
        (Some((3200, 1199)), false),
        (Some((3200, 1200)), true),
        (Some((3200, 1600)), true),
        (Some((2500, 1800)), true),
        (Some((0, 2160)), false),
    ] {
        assert_eq!(
            Probe {
                dimensions,
                ..Default::default()
            }
            .is_uhd(),
            uhd
        );
    }
}

#[test]
fn containers_require_video_and_complete_payload() {
    for ext in ["mkv", "mp4", "ts", "avi"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/video.{ext}"));
        probe(&path, None, Some("en"), false, false).unwrap();
        let data = std::fs::read(&path).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join(path.file_name().unwrap());
        for part in [&data[..4], &data[..data.len() - 1], b"oops"] {
            std::fs::write(&bad, part).unwrap();
            assert!(
                probe(&bad, None, Some("en"), false, false).is_err(),
                "{ext}"
            );
        }
    }
}

#[cfg(test)]
mod matroska_tests {
    use super::*;
    use std::fs;

    const VIDEO: &[u8] = include_bytes!("../tests/data/video.mkv");

    fn element(id: &[u8], data: &[u8]) -> Vec<u8> {
        let size = (1u64 << 56 | data.len() as u64).to_be_bytes();
        [id, &size, data].concat()
    }

    // Keep the real fixture's track descriptions and block. Omit its seek
    // table and checksums because rearranging the segment changes offsets.
    fn metadata() -> Vec<u8> {
        let root = fields(VIDEO).unwrap();
        let segment = fields(field(&root, SEGMENT).unwrap()).unwrap();
        let info = [
            element(b"\x2a\xd7\xb1", &2_000_000u32.to_be_bytes()),
            element(b"\x44\x89", &3_600_000f64.to_be_bytes()),
        ]
        .concat();
        [
            element(&INFO.to_be_bytes(), &info),
            element(&TRACKS.to_be_bytes(), field(&segment, TRACKS).unwrap()),
        ]
        .concat()
    }

    fn cluster(ticks: u32, padding: usize) -> Vec<u8> {
        let root = fields(VIDEO).unwrap();
        let segment = fields(field(&root, SEGMENT).unwrap()).unwrap();
        let cluster = fields(field(&segment, CLUSTER).unwrap()).unwrap();
        let body = [
            element(b"\xec", &vec![0; padding]),
            element(b"\xe7", &ticks.to_be_bytes()),
            element(b"\xa3", field(&cluster, 0xa3).unwrap()),
        ]
        .concat();
        element(&CLUSTER.to_be_bytes(), &body)
    }

    fn movie(segment: &[u8]) -> Vec<u8> {
        let root = fields(VIDEO).unwrap();
        [
            element(&EBML.to_be_bytes(), field(&root, EBML).unwrap()),
            element(&SEGMENT.to_be_bytes(), segment),
        ]
        .concat()
    }

    fn check(data: &[u8], runtime: Option<f64>) -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("film.mkv");
        fs::write(&path, data).unwrap();
        probe(&path, runtime.map(Runtime::Movie), Some("en"), false, false)
    }

    #[test]
    fn episode_runtime_requires_a_positive_stored_duration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("episode.mkv");
        let tracks = metadata();
        let fields = fields(&tracks).unwrap();
        for ticks in [None, Some(0.0_f64), Some(24.0 * 60_000.0)] {
            let info = ticks
                .map(|n| element(b"\x44\x89", &n.to_be_bytes()))
                .unwrap_or_default();
            let segment = [
                element(&INFO.to_be_bytes(), &info),
                element(&TRACKS.to_be_bytes(), field(&fields, TRACKS).unwrap()),
                cluster(1_440_000, 0),
            ]
            .concat();
            fs::write(&path, movie(&segment)).unwrap();
            let result = probe(
                &path,
                Some(Runtime::Episode(46.0 * 60.0)),
                Some("en"),
                false,
                false,
            );
            if ticks.is_some_and(|n| n > 0.0) {
                assert!(
                    matches!(result, Err(Error::NotImportable(reason)) if reason == "unexpected runtime")
                );
            } else {
                result.unwrap();
            }
        }
    }

    #[test]
    fn large_void_before_metadata_or_first_cluster() {
        let padding = element(b"\xec", &vec![0; LIMIT as usize + 1]);
        let tracks = metadata();
        let video = cluster(3_599_000, 0);
        for parts in [[&padding, &tracks, &video], [&tracks, &padding, &video]] {
            check(&movie(&parts.map(Vec::as_slice).concat()), Some(7200.0)).unwrap();
        }
    }

    #[test]
    fn sparse_attachment_beyond_four_gibibytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.mkv");
        let file = File::create(&path).unwrap();
        let padding = 24_700_000_000u64;
        let tail = [metadata(), cluster(3_599_000, 0)].concat();
        let header = element(
            &EBML.to_be_bytes(),
            field(&fields(VIDEO).unwrap(), EBML).unwrap(),
        );
        let size = (1u64 << 56) | (12 + padding + tail.len() as u64);
        let head = [
            header.as_slice(),
            &SEGMENT.to_be_bytes(),
            &size.to_be_bytes(),
            b"\x19\x41\xa4\x69",
            &((1u64 << 56) | padding).to_be_bytes(),
        ]
        .concat();
        file.write_all_at(&head, 0).unwrap();
        file.write_all_at(&tail, head.len() as u64 + padding)
            .unwrap();
        probe(
            &path,
            Some(Runtime::Movie(7200.0)),
            Some("en"),
            false,
            false,
        )
        .unwrap();
    }

    #[test]
    fn twenty_thousand_clusters_and_a_cut_between_clusters() {
        let mut segment = metadata();
        for i in 0..20_000 {
            segment.extend(cluster(i * 180, 0));
        }
        let mut data = movie(&segment);
        check(&data, Some(7200.0)).unwrap();
        data.pop();
        assert!(check(&data, None).is_err());
        let mut short = movie(&[metadata(), cluster(0, 0)].concat());
        let start = Element::parse(&short, 0, short.len() as u64).unwrap().end as usize;
        short[start + 4..start + 12].copy_from_slice(b"\x01\xff\xff\xff\xff\xff\xff\xff");
        assert!(check(&short, None).is_err());
    }

    #[test]
    fn late_timestamps_and_metadata_after_clusters() {
        let clusters = [cluster(0, 240), cluster(3_599_000, 240)].concat();
        check(&movie(&[clusters, metadata()].concat()), Some(7200.0)).unwrap();
    }

    #[test]
    fn malformed_headers_lengths_and_block_impostors_are_rejected() {
        let good = movie(&[metadata(), cluster(3_599_000, 0)].concat());
        for (at, byte) in [(0, 0), (4, 0), (4, 0x7f)] {
            let mut bad = good.clone();
            bad[at] = byte;
            assert!(check(&bad, None).is_err());
        }
        let fake = element(
            &CLUSTER.to_be_bytes(),
            &[
                element(b"\xe7", &3_599_000u32.to_be_bytes()),
                element(b"\xec", &[0xa3, 0xa0]),
            ]
            .concat(),
        );
        assert!(check(&movie(&[metadata(), fake].concat()), None).is_err());
        for suffix in [
            b"\xec\x00".as_slice(),
            b"\xec\x01",
            b"\xec\x7f\xfe",
            b"\x00\x80",
        ] {
            let segment = [metadata(), cluster(3_599_000, 0), suffix.to_vec()].concat();
            assert!(check(&movie(&segment), None).is_err());
        }
    }

    #[test]
    fn video_audio_language_and_runtime_are_still_required() {
        let replace = |from: &[u8], to: &[u8]| {
            let mut data = VIDEO.to_vec();
            let at = data.windows(from.len()).position(|b| b == from).unwrap();
            data[at..at + from.len()].copy_from_slice(to);
            data
        };
        let audio_only = replace(b"V_", b"X_");
        let foreign = replace(b"eng", b"pol");
        for (data, expected, reason) in [
            (audio_only.as_slice(), None, "invalid video container"),
            (
                include_bytes!("../tests/data/silent.mkv"),
                None,
                "missing audio",
            ),
            (&foreign, None, "missing target language"),
            (VIDEO, Some(7200.0), "unexpected runtime"),
        ] {
            assert!(
                matches!(check(data, expected), Err(Error::NotImportable(s)) if s == reason),
                "{reason}"
            );
        }
    }
}

#[test]
fn quicktime_ids_and_extended_language_precedence() {
    use crate::languages::quicktime;
    for id in (0..=94).chain(128..=151) {
        assert!(language(quicktime(id)).is_some(), "{id}");
    }
    for (id, expected) in [
        (0, "en"),
        (1, "fr"),
        (2, "de"),
        (95, "und"),
        (151, "nn"),
        (0x7fff, "und"),
    ] {
        assert_eq!(quicktime(id), expected);
    }
    let mut bytes = include_bytes!("../tests/data/3840x1600.mp4").to_vec();
    let at = |key: &[u8]| bytes.windows(4).rposition(|b| b == key).unwrap();
    let mdhd = at(b"mdhd");
    let parents = [at(b"moov"), at(b"trak"), at(b"mdia")];
    // This fixture keeps the moov after mdat, so sample offsets stay valid.
    assert!(at(b"mdat") < parents[0]);
    let extended = b"\0\0\0\x12elng\0\0\0\0de-DE\0";
    for tag in parents {
        let size = u32::from_be_bytes(bytes[tag - 4..tag].try_into().unwrap());
        bytes[tag - 4..tag].copy_from_slice(&(size + extended.len() as u32).to_be_bytes());
    }
    bytes[mdhd + 24..mdhd + 26].fill(0);
    bytes.splice(mdhd - 4..mdhd - 4, extended.iter().copied());
    let dir = tempfile::tempdir().unwrap();
    for ext in ["mov", "mp4", "m4v"] {
        let path = dir.path().join(format!("film.{ext}"));
        std::fs::write(&path, &bytes).unwrap();
        probe(&path, None, Some("de"), false, true).unwrap();
        assert!(matches!(probe(&path, None, Some("en"), false, true),
            Err(Error::NotImportable(reason)) if reason == "missing target language"));
    }
}
