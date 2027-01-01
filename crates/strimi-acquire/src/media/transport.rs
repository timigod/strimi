//! MPEG-TS program-specific information. M2TS prefixes each packet with
//! four arrival-time bytes. Neither PES stream IDs nor subtitles identify audio.
use super::{File, LIMIT, Probe, Read, Result, Seek};
use std::collections::HashMap;

fn word(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn length(bytes: &[u8]) -> usize {
    usize::from(word(bytes) & 0x0fff)
}

#[derive(Default)]
struct Sections {
    partial: Vec<u8>,
    next: u8,
}

impl Sections {
    // A payload may finish a previous section before the pointer, then
    // contain multiple new sections followed by stuffing.
    fn push(&mut self, packet: &[u8], mut data: &[u8], mut visit: impl FnMut(&[u8])) -> Option<()> {
        let counter = packet[3] & 15;
        if counter != self.next {
            self.partial.clear();
        }
        self.next = (counter + 1) & 15;
        if packet[1] & 0x40 != 0 {
            let (&pointer, rest) = data.split_first()?;
            let (end, start) = rest.split_at_checked(pointer.into())?;
            if !self.partial.is_empty() {
                self.append(end, &mut visit)?;
                self.partial.clear();
            }
            data = start;
        } else if self.partial.is_empty() {
            return Some(());
        }
        self.append(data, visit)
    }

    fn append(&mut self, bytes: &[u8], mut visit: impl FnMut(&[u8])) -> Option<()> {
        self.partial.extend_from_slice(bytes);
        while !self.partial.is_empty() {
            if self.partial[0] == 0xff {
                self.partial.clear();
                break;
            }
            if self.partial.len() < 3 {
                break;
            }
            let size = 3 + length(&self.partial[1..]);
            if !(12..=1024).contains(&size) {
                return None;
            }
            if self.partial.len() < size {
                break;
            }
            if self.partial[5] & 1 != 0 {
                visit(&self.partial[..size - 4]); // Exclude the CRC.
            }
            self.partial.drain(..size);
        }
        Some(())
    }
}

fn audio(kind: u8, mut descriptors: &[u8], info: &mut Probe) -> Option<()> {
    let mut private_audio = false;
    let mut text = false;
    let mut tags = Vec::new();
    while !descriptors.is_empty() {
        let (&tag, rest) = descriptors.split_first()?;
        let (&len, rest) = rest.split_first()?;
        let (body, rest) = rest.split_at_checked(len.into())?;
        descriptors = rest;
        match tag {
            0x56 | 0x59 => text = true,
            0x6a | 0x7a..=0x7c => private_audio = true,
            0x05 if matches!(
                body.get(..4),
                Some(b"AC-3" | b"EAC3" | b"DTS1" | b"DTS2" | b"DTS3" | b"Opus")
            ) =>
            {
                private_audio = true
            }
            0x0a => {
                for entry in body.as_chunks::<4>().0 {
                    tags.push(std::str::from_utf8(&entry[..3]).ok()?);
                }
            }
            _ => {}
        }
    }
    if !text
        && (matches!(kind, 0x03 | 0x04 | 0x0f | 0x11 | 0x80..=0x87)
            || kind == 0x06 && private_audio)
    {
        info.audio = true;
        for tag in tags {
            info.audio(tag);
        }
    }
    Some(())
}

fn program_map(section: &[u8], info: &mut Probe) -> Option<()> {
    let mut streams = section.get(12 + length(section.get(10..12)?)..)?;
    while !streams.is_empty() {
        let header = streams.get(..5)?;
        let (descriptors, rest) = streams[5..].split_at_checked(length(&header[3..]))?;
        audio(header[0], descriptors, info)?;
        streams = rest;
    }
    Some(())
}

pub(super) fn transport(file: &mut File, size: u64, info: &mut Probe) -> Result<bool> {
    let mut head = [0; 3 * 192];
    let n = size.min(head.len() as u64) as usize;
    let head = &mut head[..n];
    file.read_exact(head)?;
    let Some(stride) = [188usize, 192].into_iter().find(|&n| {
        size.is_multiple_of(n as u64)
            && head.len() >= 3 * n
            && head
                .chunks_exact(n)
                .take(3)
                .filter(|p| p[n - 188] == 0x47)
                .count()
                >= 2
    }) else {
        return Ok(false);
    };
    let mut buffer = vec![0; LIMIT as usize / stride * stride];
    let mut first = None;
    let mut programs = HashMap::new();
    let mut valid = true;
    // Find all PAT entries first, including when the first PMT precedes
    // the first PAT in a recording. A new map can appear anywhere. Keep
    // partially assembled tables across packet-aligned buffer boundaries.
    for pat in [true, false] {
        file.rewind()?;
        let mut left = size;
        let mut skipped = false;
        let mut sections = HashMap::<u16, Sections>::new();
        while left > 0 {
            let n = left.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..n])?;
            left -= n as u64;
            for frame in buffer[..n].chunks_exact(stride) {
                let packet = &frame[stride - 188..];
                let control = packet[3] & 0x30;
                let start = if control & 0x20 == 0 {
                    4
                } else {
                    5 + usize::from(packet[4])
                };
                let damaged = match control {
                    0 => true,
                    0x20 => start != packet.len(),
                    _ => start >= packet.len(),
                };
                if packet[0] != 0x47 || packet[1] & 0x80 != 0 || damaged {
                    if skipped {
                        return Ok(false);
                    }
                    skipped = true;
                    sections.clear();
                    continue;
                }
                if control == 0x20 {
                    continue;
                }
                let data = &packet[start..];
                let pid = word(&packet[1..]) & 0x1fff;
                if pat && pid == 0 {
                    let read = sections.entry(pid).or_default().push(packet, data, |s| {
                        if s[0] == 0 {
                            for entry in s[8..].as_chunks::<4>().0 {
                                if word(entry) != 0 {
                                    programs.insert(word(&entry[2..]) & 0x1fff, word(entry));
                                }
                            }
                        }
                    });
                    valid &= read.is_some();
                } else if !pat && let Some(&program) = programs.get(&pid) {
                    let read = sections.entry(pid).or_default().push(packet, data, |s| {
                        if s[0] == 2 && word(&s[3..]) == program {
                            valid &= program_map(s, info).is_some();
                        }
                    });
                    valid &= read.is_some();
                } else if !pat
                    && packet[1] & 0x40 != 0
                    && matches!(data.get(..4), Some([0, 0, 1, 0xe0..=0xef]))
                {
                    info.video = true;
                    if let Some(p) = data.get(..14)
                        && p[7] & 0x80 != 0
                    {
                        let pts = (u64::from(p[9] & 14) << 29)
                            | (u64::from(word(&p[10..]) >> 1) << 15)
                            | u64::from(word(&p[12..]) >> 1);
                        let origin = *first.get_or_insert(pts);
                        info.duration =
                            Some((pts.wrapping_sub(origin) % (1 << 33)) as f64 / 90000.0);
                    }
                }
            }
        }
    }
    Ok(valid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_audio_needs_a_codec_and_text_cannot_grant_english() {
        let ger = b"\x0a\x04ger\0";
        for kind in [3, 4, 15, 17, 128, 129, 130, 131, 132, 133, 134, 135] {
            let mut probe = Probe::default();
            audio(kind, ger, &mut probe).unwrap();
            assert!(probe.tagged_audio && !probe.wanted_audio);
        }
        for codec in [
            b"\x6a\0".as_slice(),
            b"\x7a\0",
            b"\x7b\0",
            b"\x7c\0",
            b"\x05\x04AC-3",
            b"\x05\x04EAC3",
            b"\x05\x04DTS1",
            b"\x05\x04DTS2",
            b"\x05\x04DTS3",
            b"\x05\x04Opus",
        ] {
            let mut probe = Probe::default();
            audio(6, &[ger, codec].concat(), &mut probe).unwrap();
            assert!(probe.tagged_audio && !probe.wanted_audio);
            for text in [b"\x56\0", b"\x59\0"] {
                audio(6, &[codec, b"\x0a\x04eng\0", text].concat(), &mut probe).unwrap();
                assert!(!probe.wanted_audio);
            }
            audio(6, &[codec, ger, b"\x0a\x08fra\0eng\0"].concat(), &mut probe).unwrap();
            assert!(probe.wanted_audio);
        }
        for kind in [6, 27, 36] {
            let mut probe = Probe::default();
            audio(kind, ger, &mut probe).unwrap();
            assert!(!probe.audio);
        }
    }

    #[test]
    fn section_pointer_completes_a_split_table_before_another_starts() {
        let mut sections = Sections::default();
        let section = [0, 0xb0, 9, 0, 1, 0xc1, 0, 0, 0, 0, 0, 0];
        let mut count = 0;
        let mut visit = |body: &[u8]| {
            assert_eq!(body, &section[..8]);
            count += 1;
        };
        sections
            .push(
                &[0, 64, 0, 15],
                &[&[0][..], &section[..2]].concat(),
                &mut visit,
            )
            .unwrap();
        sections
            .push(
                &[0, 64, 0, 0],
                &[&[10][..], &section[2..], &section, &[255]].concat(),
                &mut visit,
            )
            .unwrap();
        assert_eq!(count, 2);
    }
}

#[test]
fn program_maps_between_large_runs_of_padding_still_count() {
    let ts = include_bytes!("../../tests/data/ger.ts");
    for (ext, prefix) in [("ts", 0), ("m2ts", 4)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("film.{ext}"));
        let mut filler = vec![0; prefix];
        filler.extend([0x47, 0x1f, 0xff, 0x10]);
        filler.resize(prefix + 188, 0xff);
        let padding = filler.repeat(12_000);
        let mut bytes = padding.clone();
        for packet in ts.as_chunks::<188>().0 {
            bytes.extend(&filler[..prefix]);
            bytes.extend(packet);
        }
        bytes.extend(&padding);
        std::fs::write(&path, bytes).unwrap();
        super::probe(&path, None, Some("de"), false, false).unwrap();
        assert!(
            matches!(super::probe(&path, None, Some("en"), false, false),
            Err(super::Error::NotImportable(reason)) if reason == "missing target language")
        );
    }
}

#[test]
fn one_damaged_packet_does_not_hide_the_program_language() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("movie.ts");
    let ts = include_bytes!("../../tests/data/ger.ts");
    for header in [[0, 0x1f, 0xff, 0x10], [0x47, 0x9f, 0xff, 0x10]] {
        let mut packet = [0xff; 188];
        packet[..4].copy_from_slice(&header);
        std::fs::write(&path, [packet.as_slice(), ts].concat()).unwrap();
        super::probe(&path, None, Some("de"), false, false).unwrap();
        assert!(
            matches!(super::probe(&path, None, Some("en"), false, false),
            Err(super::Error::NotImportable(reason)) if reason == "missing target language")
        );
    }
}

#[test]
fn a_single_lost_payload_bit_or_bad_adaptation_length_is_recoverable() {
    let dir = tempfile::tempdir().unwrap();
    let ts = include_bytes!("../../tests/data/ger.ts");
    for (ext, prefix) in [("ts", 0), ("m2ts", 4)] {
        let path = dir.path().join(format!("one-bit.{ext}"));
        let stride = prefix + 188;
        let mut recording = Vec::new();
        for packet in ts.as_chunks::<188>().0 {
            recording.extend_from_slice(&[0; 4][..prefix]);
            recording.extend_from_slice(packet);
        }
        // Extend the video PID with payload-only packets through packet 201.
        for n in recording.len() / stride..202 {
            recording.extend_from_slice(&[0; 4][..prefix]);
            recording.extend_from_slice(&[0x47, 1, 0, 0x10 | (n as u8 & 15)]);
            recording.extend_from_slice(&[0xff; 184]);
        }
        let at = 200 * stride + prefix;
        for (control, length) in [(0, None), (0x30, Some(255)), (0x20, Some(2))] {
            let mut bytes = recording.clone();
            bytes[at + 3] ^= 0x10;
            bytes[at + 3] |= control;
            if let Some(length) = length {
                bytes[at + 4] = length;
            }
            std::fs::write(&path, &bytes).unwrap();
            super::probe(&path, None, Some("de"), false, false).unwrap();
            assert!(
                matches!(super::probe(&path, None, Some("ja"), false, false),
                Err(super::Error::NotImportable(reason)) if reason == "missing target language")
            );
            bytes[at + stride] = 0;
            std::fs::write(&path, &bytes).unwrap();
            assert!(!super::contains_video(&path).unwrap());
        }
    }
}
