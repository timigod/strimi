//! Bounded structural probe. Read track metadata, container boundaries
//! and timestamps, skipping bulk payload by offset. This does not decode video.
use crate::{Error, Result};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
const LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Default)]
struct Probe {
    video: bool,
    audio: bool,
    accessible: bool,
    duration: Option<f64>,
}
fn english(code: &str) -> bool {
    let base = code.split(['-', '_']).next().unwrap_or_default();
    base.eq_ignore_ascii_case("eng") || base.eq_ignore_ascii_case("en")
}
impl Probe {
    fn audio(&mut self, code: &str) {
        self.audio = true;
        self.accessible |= code.is_empty() || code.eq_ignore_ascii_case("und") || english(code);
    }
}

pub(crate) fn validate(path: &Path, target: &crate::scoring::Target, count: usize) -> Result<()> {
    let expected = target
        .episode_map
        .runtime_seconds
        .map(|n| f64::from(n) * count as f64);
    let original = target.original_language.as_deref().unwrap_or("und");
    let english_target = english(original) || matches!(original, "" | "und");
    probe(path, expected, english_target, target.episode_map.silent)
}

/// Identify an unindexed video without imposing import language or audio
/// requirements. An unreadable file cannot prove that a folder is empty.
pub fn contains_video(path: &Path) -> Result<bool> {
    match probe(path, None, false, true) {
        Ok(()) => Ok(true),
        Err(Error::NotImportable(_)) => Ok(false),
        Err(error) => Err(error),
    }
}

fn probe(path: &Path, expected: Option<f64>, english_target: bool, silent: bool) -> Result<()> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut head = Vec::new();
    (&mut file).take(LIMIT).read_to_end(&mut head)?;
    let mut info = Probe::default();
    let valid = match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "mkv" => matroska(&mut file, &head, size, &mut info).is_some(),
        "mp4" | "m4v" | "mov" => bmff(&mut file, size, &mut info)?,
        "ts" => transport(&mut file, &head, size, &mut info)?,
        "avi" => avi(&head, size, &mut info),
        _ => false,
    };
    if !valid || !info.video {
        return Err(Error::NotImportable("invalid video container".into()));
    }
    if !info.audio && !silent {
        return Err(Error::NotImportable("missing audio".into()));
    }
    if info.audio && english_target && !info.accessible {
        return Err(Error::NotImportable("missing target language".into()));
    }
    if expected.is_some_and(|want| {
        info.duration
            .is_none_or(|actual| !(want * 0.5..=want * 2.5).contains(&actual))
    }) {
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

fn element<'a>(bytes: &'a [u8], id: &[u8], remaining: u64) -> Option<(&'a [u8], usize)> {
    let after = bytes.strip_prefix(id)?;
    let (width, n) = vint(after)?;
    let start = id.len() + width;
    let max = remaining.checked_sub(start as u64)?;
    let n = if n == (1u64 << (7 * width)) - 1 {
        max
    } else {
        n
    };
    if n > max {
        return None;
    }
    let end = start.checked_add(usize::try_from(n).ok()?)?;
    Some((&bytes[start..end.min(bytes.len())], end))
}
fn child<'a>(mut data: &'a [u8], id: &[u8], mut left: u64) -> Option<&'a [u8]> {
    for _ in 0..4096 {
        let width = data.first()?.leading_zeros() as usize + 1;
        let tag = data.get(..width)?;
        let (body, end) = element(data, tag, left)?;
        if tag == id {
            return Some(body);
        }
        data = data.get(end..)?;
        left = left.checked_sub(end as u64)?;
    }
    None
}
fn unsigned(data: &[u8]) -> Option<u64> {
    (1..=8)
        .contains(&data.len())
        .then(|| data.iter().fold(0, |n, b| n << 8 | u64::from(*b)))
}

fn tracks(mut data: &[u8], info: &mut Probe) -> Option<()> {
    for _ in 0..4096 {
        if data.is_empty() {
            return Some(());
        }
        let width = data[0].leading_zeros() as usize + 1;
        let tag = data.get(..width)?;
        let (entry, end) = element(data, tag, data.len() as u64)?;
        data = data.get(end..)?;
        if tag != [0xae] {
            continue;
        }
        let field = |id: &[u8]| child(entry, id, entry.len() as u64);
        let code = std::str::from_utf8(
            field(b"\x22\xb5\x9d")
                .or_else(|| field(b"\x22\xb5\x9c"))
                .unwrap_or(b"und"),
        )
        .ok()?
        .trim_end_matches('\0');
        let codec = field(b"\x86")?;
        match unsigned(field(b"\x83")?)? {
            1 if codec.starts_with(b"V_") => info.video = true,
            2 if codec.starts_with(b"A_") => info.audio(code),
            17 if codec.starts_with(b"S_") => info.accessible |= english(code),
            _ => {}
        }
    }
    None
}

fn matroska(file: &mut File, bytes: &[u8], size: u64, probe: &mut Probe) -> Option<()> {
    let (header, end) = element(bytes, b"\x1a\x45\xdf\xa3", size)?;
    if !matches!(
        child(header, b"\x42\x82", header.len() as u64)?,
        b"matroska" | b"webm"
    ) {
        return None;
    }
    let rest = bytes.get(end..)?;
    let (segment, n) = element(rest, b"\x18\x53\x80\x67", size - end as u64)?;
    let start = 4 + vint(rest.get(4..)?)?.0;
    let length = (n - start) as u64;
    let info = child(segment, b"\x15\x49\xa9\x66", length)?;
    let scale = match child(info, b"\x2a\xd7\xb1", info.len() as u64) {
        Some(raw) => unsigned(raw)? as f64 / 1e9,
        None => 0.001,
    };
    if let Some(value) = child(info, b"\x44\x89", info.len() as u64) {
        let ticks = match value.len() {
            4 => f32::from_be_bytes(value.try_into().ok()?) as f64,
            8 => f64::from_be_bytes(value.try_into().ok()?),
            _ => return None,
        };
        let duration = ticks * scale;
        if !duration.is_finite() || duration <= 0.0 {
            return None;
        }
        probe.duration = Some(duration);
    }
    tracks(child(segment, b"\x16\x54\xae\x6b", length)?, probe)?;
    let cluster = child(segment, b"\x1f\x43\xb6\x75", length)?;
    if cluster.len() <= 12 || !cluster.iter().any(|b| matches!(b, 0xa3 | 0xa0)) {
        return None;
    }
    // Skip payload by declared length. This also checks the last cluster of
    // unknown-size segments and catches cuts exactly between clusters.
    let mut pos = (end + start) as u64;
    let limit = pos + length;
    let mut last = None;
    for _ in 0..16384 {
        if pos == limit {
            let last = last?;
            return probe
                .duration
                .is_none_or(|d| last + 60.0 >= d * 0.8)
                .then_some(());
        }
        let mut buf = [0; 96];
        let width = (limit - pos).min(buf.len() as u64) as usize;
        file.seek(SeekFrom::Start(pos)).ok()?;
        file.read_exact(&mut buf[..width]).ok()?;
        let data = &buf[..width];
        let tag = data.get(..data[0].leading_zeros() as usize + 1)?;
        let (body, span) = element(data, tag, limit - pos)?;
        if tag == b"\x1f\x43\xb6\x75" {
            last = Some(unsigned(child(body, b"\xe7", span as u64)?)? as f64 * scale);
        }
        pos += span as u64;
    }
    None
}

fn contains(data: &[u8], pattern: &[u8]) -> bool {
    data.windows(pattern.len()).any(|w| w == pattern)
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
    fn children(self, file: &mut File) -> Result<Vec<Self>> {
        let mut list = vec![];
        let mut pos = self.start;
        while pos < self.end {
            let head = self.read::<8>(file, pos - self.start)?;
            let n = u32::from_be_bytes(head[..4].try_into().unwrap());
            let (size, width) = match n {
                0 => (self.end - pos, 8),
                1 => (
                    u64::from_be_bytes(self.read(file, pos - self.start + 8)?),
                    16,
                ),
                _ => (u64::from(n), 8),
            };
            if size < width || size > self.end - pos || list.len() >= 256 {
                return Err(Error::NotImportable("invalid movie atom".into()));
            }
            list.push(Self {
                tag: head[4..].try_into().unwrap(),
                start: pos + width,
                end: pos + size,
            });
            pos += size;
        }
        Ok(list)
    }
    fn child(self, file: &mut File, tag: &[u8; 4]) -> Result<Self> {
        self.children(file)?
            .into_iter()
            .find(|a| &a.tag == tag)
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
    let atoms = Atom {
        tag: *b"root",
        start: 0,
        end: size,
    }
    .children(file)?;
    if atoms
        .first()
        .is_none_or(|a| !matches!(&a.tag, b"ftyp" | b"moov" | b"wide" | b"free" | b"mdat"))
        || !atoms
            .iter()
            .any(|a| &a.tag == b"mdat" && a.end - a.start > 8)
    {
        return Ok(false);
    }
    let mut movies = atoms.iter().filter(|a| &a.tag == b"moov");
    let Some(movie) = movies.next() else {
        return Ok(false);
    };
    if movies.next().is_some() {
        return Ok(false);
    }
    let duration = movie.child(file, b"mvhd")?.timing(file)?.0;
    for track in movie.children(file)?.iter().filter(|a| &a.tag == b"trak") {
        let media = track.child(file, b"mdia")?;
        let handler = media.child(file, b"hdlr")?.read::<4>(file, 8)?;
        let header = media.child(file, b"mdhd")?;
        let (seconds, offset) = header.timing(file)?;
        let lang = u16::from_be_bytes(header.read(file, offset)?);
        let code = [10, 5, 0].map(|shift| ((lang >> shift) & 31) as u8 + 96);
        let code = if lang == 0 {
            "und"
        } else {
            std::str::from_utf8(&code).unwrap()
        };
        match &handler {
            b"vide" | b"soun" => {
                let table = media.child(file, b"minf")?.child(file, b"stbl")?;
                let desc = table.child(file, b"stsd")?;
                if u32::from_be_bytes(desc.read(file, 4)?) == 0 || desc.end - desc.start < 16 {
                    return Ok(false);
                }
                for a in table
                    .children(file)?
                    .iter()
                    .filter(|a| matches!(&a.tag, b"stco" | b"co64"))
                {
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
                    if !atoms
                        .iter()
                        .any(|m| &m.tag == b"mdat" && (m.start..m.end).contains(&at))
                    {
                        return Ok(false);
                    }
                }
                if &handler == b"vide" {
                    info.video = true;
                    info.duration = seconds.or(duration);
                } else {
                    info.audio(code);
                }
            }
            b"subt" | b"sbtl" | b"text" | b"clcp" => info.accessible |= english(code),
            _ => {}
        }
    }
    Ok(true)
}

fn transport(file: &mut File, head: &[u8], size: u64, info: &mut Probe) -> Result<bool> {
    if !size.is_multiple_of(188) || size < 3 * 188 {
        return Ok(false);
    }
    let mut tail = vec![];
    if size > LIMIT {
        file.seek(SeekFrom::Start(size - LIMIT / 188 * 188))?;
        file.take(LIMIT).read_to_end(&mut tail)?;
    }
    let mut first = None;
    for packet in head
        .as_chunks::<188>()
        .0
        .iter()
        .chain(tail.as_chunks::<188>().0)
    {
        if packet[0] != 0x47 || packet[1] & 0x80 != 0 || packet[3] & 0x30 == 0 {
            return Ok(false);
        }
        if packet[1] & 0x40 != 0 && packet[3] & 0x10 != 0 {
            let start = if packet[3] & 0x20 == 0 {
                4
            } else {
                5 + packet[4] as usize
            };
            match packet.get(start..start + 4) {
                Some([0, 0, 1, 0xe0..=0xef]) => {
                    info.video = true;
                    if let Some(p) = packet.get(start..start + 14)
                        && p[7] & 0x80 != 0
                    {
                        let pts = (u64::from(p[9] & 14) << 29)
                            | (u64::from(u16::from_be_bytes([p[10], p[11]]) >> 1) << 15)
                            | u64::from(u16::from_be_bytes([p[12], p[13]]) >> 1);
                        let origin = *first.get_or_insert(pts);
                        info.duration =
                            Some((pts.wrapping_sub(origin) % (1 << 33)) as f64 / 90000.0);
                    }
                }
                Some([0, 0, 1, 0xc0..=0xdf | 0xbd]) => info.audio("und"),
                _ => {}
            }
        }
    }
    Ok(true)
}
fn avi(bytes: &[u8], size: u64, info: &mut Probe) -> bool {
    info.video = contains(bytes, b"vids");
    if contains(bytes, b"auds") {
        info.audio("und");
    }
    if let Some(i) = bytes.windows(4).position(|w| w == b"avih")
        && let Some(header) = bytes.get(i + 8..i + 28)
    {
        let micros = u32::from_le_bytes(header[..4].try_into().unwrap());
        let frames = u32::from_le_bytes(header[16..].try_into().unwrap());
        info.duration = Some(f64::from(micros) * f64::from(frames) / 1e6);
    }
    bytes.len() > 64
        && bytes.starts_with(b"RIFF")
        && &bytes[8..12] == b"AVI "
        && u64::from(u32::from_le_bytes(bytes[4..8].try_into().unwrap())) + 8 <= size
        && [b"hdrl", b"avih", b"strh", b"movi"]
            .iter()
            .all(|t| contains(bytes, *t))
        && (contains(bytes, b"00dc") || contains(bytes, b"00db"))
}

#[test]
fn containers_require_video_and_complete_payload() {
    for ext in ["mkv", "mp4", "ts", "avi"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/video.{ext}"));
        probe(&path, None, true, false).unwrap();
        let data = std::fs::read(&path).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join(path.file_name().unwrap());
        for part in [&data[..4], &data[..data.len() - 1], b"oops"] {
            std::fs::write(&bad, part).unwrap();
            assert!(probe(&bad, None, true, false).is_err(), "{ext}");
        }
    }
}
