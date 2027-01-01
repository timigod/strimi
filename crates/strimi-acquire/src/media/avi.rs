//! RIFF lengths exclude the header and word-alignment byte. Seek over each
//! payload, including movi, before looking for the next list or AVIX segment.
use super::{Error, File, Probe, Read, Result, Seek, SeekFrom, language};
use std::collections::BTreeMap;

struct Chunk {
    tag: [u8; 4],
    start: u64,
    end: u64,
}

fn invalid() -> Error {
    Error::NotImportable("invalid AVI chunk".into())
}

impl Chunk {
    fn read<const N: usize>(&self, file: &mut File) -> Result<[u8; N]> {
        if self.end - self.start < N as u64 {
            return Err(invalid());
        }
        file.seek(SeekFrom::Start(self.start))?;
        let mut bytes = [0; N];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn list(mut self, file: &mut File) -> Result<Self> {
        self.tag = self.read(file)?;
        self.start += 4;
        Ok(self)
    }

    fn next(&mut self, file: &mut File) -> Result<Option<Self>> {
        if self.start == self.end {
            return Ok(None);
        }
        let header = self.read::<8>(file)?;
        let len = u64::from(u32::from_le_bytes(header[4..].try_into().unwrap()));
        let start = self.start + 8;
        if len > self.end - start {
            return Err(invalid());
        }
        let end = start + len;
        // Some writers omit the last alignment byte at the parent boundary.
        self.start = (end + len % 2).min(self.end);
        Ok(Some(Self {
            tag: header[..4].try_into().unwrap(),
            start,
            end,
        }))
    }
}

#[derive(Default)]
struct Avi {
    audio: Vec<u16>,
    names: BTreeMap<[u8; 4], String>,
    header: bool,
    video_data: bool,
}

impl Avi {
    fn stream(&mut self, file: &mut File, mut list: Chunk, info: &mut Probe) -> Result<()> {
        let mut video = false;
        while let Some(chunk) = list.next(file)? {
            match &chunk.tag {
                b"strh" => {
                    let header = chunk.read::<16>(file)?;
                    video = &header[..4] == b"vids" && !info.video;
                    info.video |= video;
                    if &header[..4] == b"auds" {
                        self.audio
                            .push(u16::from_le_bytes([header[14], header[15]]));
                    }
                }
                b"strf" if video && chunk.end - chunk.start >= 40 => {
                    let format = chunk.read::<12>(file)?;
                    let width = i32::from_le_bytes(format[4..8].try_into().unwrap());
                    let height = i32::from_le_bytes(format[8..12].try_into().unwrap());
                    info.dimensions = Some((width.max(0) as u64, height.unsigned_abs().into()));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn headers(&mut self, file: &mut File, mut list: Chunk, info: &mut Probe) -> Result<()> {
        while let Some(chunk) = list.next(file)? {
            match &chunk.tag {
                b"avih" => {
                    let body = chunk.read::<40>(file)?;
                    let value = |i| u32::from_le_bytes(body[i..i + 4].try_into().unwrap());
                    info.duration = Some(f64::from(value(0)) * f64::from(value(16)) / 1e6);
                    info.dimensions
                        .get_or_insert((value(32).into(), value(36).into()));
                    self.header = true;
                }
                b"LIST" => {
                    let stream = chunk.list(file)?;
                    if &stream.tag == b"strl" {
                        self.stream(file, stream, info)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn metadata(&mut self, file: &mut File, mut list: Chunk) -> Result<()> {
        while let Some(chunk) = list.next(file)? {
            if &chunk.tag != b"ILNG" && !chunk.tag.starts_with(b"IAS") {
                continue;
            }
            let len = chunk.end - chunk.start;
            if len > 256 {
                return Err(invalid());
            }
            let mut bytes = vec![0; len as usize];
            file.read_exact(&mut bytes)?;
            if let Some(tag) = std::str::from_utf8(&bytes)
                .ok()
                .and_then(|s| language(s.trim_end_matches('\0')))
            {
                self.names.insert(chunk.tag, tag);
            }
        }
        Ok(())
    }
}

// Check for a video frame without searching arbitrary compressed bytes.
// A movi list can store frames directly or group them into rec lists.
fn has_frame(file: &mut File, mut list: Chunk) -> Result<bool> {
    while let Some(chunk) = list.next(file)? {
        if matches!(&chunk.tag, b"00dc" | b"00db") && chunk.start < chunk.end {
            return Ok(true);
        }
        if &list.tag == b"movi" && &chunk.tag == b"LIST" {
            let record = chunk.list(file)?;
            if &record.tag == b"rec " && has_frame(file, record)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(super) fn probe(file: &mut File, size: u64, info: &mut Probe) -> Result<bool> {
    let mut root = Chunk {
        tag: *b"root",
        start: 0,
        end: size,
    };
    let mut avi = Avi::default();
    let mut expected = b"AVI ";
    while root.start < root.end {
        // Padding and unrelated trailers have no RIFF length field. Continue
        // to validate every actual AVIX segment, including its INFO tags.
        if avi.video_data && (root.end - root.start < 4 || &root.read::<4>(file)? != b"RIFF") {
            break;
        }
        let chunk = root.next(file)?.ok_or_else(invalid)?;
        if &chunk.tag != b"RIFF" {
            return Ok(false);
        }
        let mut segment = chunk.list(file)?;
        if &segment.tag != expected {
            return Ok(false);
        }
        expected = b"AVIX";
        while let Some(chunk) = segment.next(file)? {
            if &chunk.tag != b"LIST" {
                continue;
            }
            let list = chunk.list(file)?;
            match &list.tag {
                b"hdrl" => avi.headers(file, list, info)?,
                b"INFO" => avi.metadata(file, list)?,
                b"movi" if !avi.video_data => avi.video_data = has_frame(file, list)?,
                _ => {}
            }
        }
    }
    // INFO can come before or after the headers. Only audio streams consume
    // IAS numbers. The stream's Windows language identifier takes precedence.
    for (i, id) in avi.audio.into_iter().enumerate() {
        let code = language(crate::languages::avi(id));
        let numbered = u8::try_from(i)
            .ok()
            .filter(|&n| n < 9)
            .and_then(|n| avi.names.get(&[b'I', b'A', b'S', b'1' + n]));
        let tag = code
            .as_ref()
            .or(numbered)
            .or_else(|| avi.names.get(b"ILNG"));
        info.audio(tag.map_or("und", String::as_str));
    }
    Ok(avi.header && avi.video_data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailers_and_unpadded_final_chunks_preserve_track_checks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("movie.avi");
        let video = include_bytes!("../../tests/data/video.avi").as_slice();
        for trailer in [b"\0\0\0\0".as_slice(), &[0; 128], b"TAG", b"JUNKtrailer"] {
            std::fs::write(&path, [video, trailer].concat()).unwrap();
            super::super::probe(&path, None, Some("en"), false, false).unwrap();
        }
        let segment = b"RIFF\x1b\0\0\0AVIXLIST\x0f\0\0\0INFOIAS1\x03\0\0\0ger";
        std::fs::write(&path, [video, segment].concat()).unwrap();
        super::super::probe(&path, None, Some("de"), false, false).unwrap();
        assert!(super::super::probe(&path, None, Some("en"), false, false).is_err());
        std::fs::write(&path, [video, b"RIFF"].concat()).unwrap();
        assert!(super::super::probe(&path, None, Some("en"), false, false).is_err());
    }

    #[test]
    fn late_stream_headers_and_continuation_lists_are_bounded_by_their_segment() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("movie.avi");
        let mut bytes = include_bytes!("../../tests/data/video.avi").to_vec();
        let movi = bytes.windows(4).position(|s| s == b"movi").unwrap() - 8;
        let headers = bytes.drain(12..movi).collect::<Vec<_>>();
        bytes.extend(headers);
        let audio = bytes.windows(4).position(|s| s == b"auds").unwrap();
        bytes[audio + 14..audio + 16].copy_from_slice(&0x0407u16.to_le_bytes());
        let check = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            assert!(
                matches!(super::super::probe(&path, None, Some("en"), false, false),
                Err(Error::NotImportable(reason)) if reason == "missing target language")
            );
            super::super::probe(&path, None, Some("de"), false, false).unwrap();
        };
        check(&bytes);
        bytes[audio + 14..audio + 16].fill(0);
        bytes.extend(b"RIFF\x1c\0\0\0AVIXLIST\x10\0\0\0INFOIAS1\x04\0\0\0ger\0");
        check(&bytes);
        for size in [0u32, 3, 17, u32::MAX] {
            let len = bytes.len();
            bytes[len - 20..len - 16].copy_from_slice(&size.to_le_bytes());
            std::fs::write(&path, &bytes).unwrap();
            assert!(super::super::probe(&path, None, Some("de"), false, false).is_err());
        }
    }
}
