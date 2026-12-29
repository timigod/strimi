//! Bounded structural probe. Read at most a prefix and a movie header,
//! skipping bulk payload by offset. This does not decode the video.
use crate::{Error, Result};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
const LIMIT: u64 = 2 * 1024 * 1024;

pub(crate) fn validate(path: &Path) -> Result<()> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut head = Vec::new();
    (&mut file).take(LIMIT).read_to_end(&mut head)?;
    let valid = match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "mkv" => matroska(&head, size).is_some(),
        "mp4" | "m4v" | "mov" => bmff(&mut file, size)?,
        "ts" => transport(&head, size),
        "avi" => avi(&head, size),
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(Error::NotImportable("invalid video container".into()))
    }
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
fn matroska(bytes: &[u8], size: u64) -> Option<()> {
    let (header, end) = element(bytes, b"\x1a\x45\xdf\xa3", size)?;
    if !matches!(
        child(header, b"\x42\x82", header.len() as u64)?,
        b"matroska" | b"webm"
    ) {
        return None;
    }
    let rest = bytes.get(end..)?;
    let (segment, n) = element(rest, b"\x18\x53\x80\x67", size - end as u64)?;
    let length = (n - 4 - vint(rest.get(4..)?)?.0) as u64;
    let info = child(segment, b"\x15\x49\xa9\x66", length)?;
    if let Some(value) = child(info, b"\x44\x89", info.len() as u64) {
        let seconds = match value.len() {
            4 => f32::from_be_bytes(value.try_into().ok()?) as f64,
            8 => f64::from_be_bytes(value.try_into().ok()?),
            _ => return None,
        };
        if !seconds.is_finite() || seconds <= 0.0 {
            return None;
        }
    }
    let tracks = child(segment, b"\x16\x54\xae\x6b", length)?;
    let cluster = child(segment, b"\x1f\x43\xb6\x75", length)?;
    (contains(tracks, b"\x83\x81\x01")
        && contains(tracks, b"V_")
        && cluster.len() > 12
        && cluster.iter().any(|b| matches!(b, 0xa3 | 0xa0)))
    .then_some(())
}
fn contains(data: &[u8], pattern: &[u8]) -> bool {
    data.windows(pattern.len()).any(|w| w == pattern)
}

fn bmff(file: &mut File, size: u64) -> Result<bool> {
    let mut offset = 0;
    let (mut video, mut payload) = (false, false);
    for _ in 0..128 {
        if offset == size {
            return Ok(video && payload);
        }
        if size - offset < 8 {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(offset))?;
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let mut n = u64::from(u32::from_be_bytes(header[..4].try_into().unwrap()));
        let mut width = 8;
        if n == 1 {
            if size - offset < 16 {
                return Ok(false);
            }
            let mut large = [0; 8];
            file.read_exact(&mut large)?;
            n = u64::from_be_bytes(large);
            width = 16;
        } else if n == 0 {
            n = size - offset
        }
        if n < width || n > size - offset {
            return Ok(false);
        }
        let tag = &header[4..];
        if offset == 0 && !matches!(tag, b"ftyp" | b"moov" | b"wide" | b"free" | b"mdat") {
            return Ok(false);
        }
        if tag == b"mdat" && n > width + 8 {
            payload = true
        }
        if tag == b"moov" {
            if video {
                return Ok(false);
            }
            let mut data = Vec::new();
            file.take((n - width).min(LIMIT)).read_to_end(&mut data)?;
            video = [b"mvhd", b"trak", b"mdia", b"hdlr", b"vide", b"stsd"]
                .iter()
                .all(|t| contains(&data, *t));
            if !video {
                return Ok(false);
            }
        }
        offset += n;
    }
    Ok(false)
}

fn transport(bytes: &[u8], size: u64) -> bool {
    if !size.is_multiple_of(188) || size < 3 * 188 {
        return false;
    }
    let mut video = false;
    for packet in bytes.as_chunks::<188>().0 {
        if packet[0] != 0x47 || packet[1] & 0x80 != 0 || packet[3] & 0x30 == 0 {
            return false;
        }
        if packet[1] & 0x40 != 0 && packet[3] & 0x10 != 0 {
            let start = if packet[3] & 0x20 == 0 {
                4
            } else {
                5 + packet[4] as usize
            };
            video |= matches!(packet.get(start..start + 4), Some([0, 0, 1, 0xe0..=0xef]));
        }
    }
    video
}
fn avi(bytes: &[u8], size: u64) -> bool {
    bytes.len() > 64
        && bytes.starts_with(b"RIFF")
        && &bytes[8..12] == b"AVI "
        && u64::from(u32::from_le_bytes(bytes[4..8].try_into().unwrap())) + 8 <= size
        && [b"hdrl", b"avih", b"strh", b"vids", b"movi"]
            .iter()
            .all(|t| contains(bytes, *t))
        && (contains(bytes, b"00dc") || contains(bytes, b"00db"))
}

#[test]
fn containers_require_video_and_complete_payload() {
    for ext in ["mkv", "mp4", "ts", "avi"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/video.{ext}"));
        validate(&path).unwrap();
        let data = std::fs::read(&path).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join(path.file_name().unwrap());
        for part in [&data[..4], &data[..data.len() - 1], b"oops"] {
            std::fs::write(&bad, part).unwrap();
            assert!(validate(&bad).is_err(), "{ext}");
        }
    }
}
