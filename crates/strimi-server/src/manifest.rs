//! Rewrites HLS playlists so that a browser only ever sees Strimi's addresses.
//!
//! This is an allowlist. A tag Strimi does not know is dropped, because a tag
//! nobody has read could carry an upstream address or token.

use crate::gate::Kind;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Child {
    Playlist,
    Map,
    Segment,
    Text,
}

impl Child {
    pub fn kind(self) -> Kind {
        match self {
            Self::Playlist => Kind::Playlist,
            Self::Map | Self::Segment => Kind::Segment,
            Self::Text => Kind::Text,
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("playlist refused: {0}")]
pub struct Refused(pub &'static str);

/// Tags that are copied as they are.
const PLAIN: &[&str] = &[
    "#EXTM3U",
    "#EXT-X-VERSION",
    "#EXT-X-TARGETDURATION",
    "#EXT-X-MEDIA-SEQUENCE",
    "#EXT-X-DISCONTINUITY-SEQUENCE",
    "#EXT-X-DISCONTINUITY",
    "#EXT-X-PLAYLIST-TYPE",
    "#EXT-X-ENDLIST",
    "#EXT-X-BYTERANGE",
    "#EXT-X-PROGRAM-DATE-TIME",
    "#EXT-X-INDEPENDENT-SEGMENTS",
    "#EXT-X-I-FRAMES-ONLY",
    "#EXT-X-START",
    "#EXT-X-GAP",
    "#EXT-X-BITRATE",
];

/// `mint` gives the signed address for an upstream one, or refuses it.
pub fn rewrite<E: From<Refused>>(
    text: &str,
    mut mint: impl FnMut(Child, &str) -> Result<String, E>,
) -> Result<String, E> {
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(str::trim);
    if lines.next() != Some("#EXTM3U") {
        return Err(Refused("not a playlist").into());
    }
    let mut out = String::with_capacity(text.len());
    out.push_str("#EXTM3U\n");
    let mut next_is_playlist = false;

    for line in lines.filter(|line| !line.is_empty()) {
        if !line.starts_with('#') {
            let kind = if std::mem::take(&mut next_is_playlist) {
                Child::Playlist
            } else {
                segment_kind(line)
            };
            out.push_str(&mint(kind, line)?);
            out.push('\n');
            continue;
        }
        let (tag, value) = line.split_once(':').unwrap_or((line, ""));
        match tag {
            _ if PLAIN.contains(&tag) => out.push_str(line),
            "#EXTINF" => {
                // The title after the comma is free text, so it is left out.
                let seconds = value.split(',').next().unwrap_or_default().trim();
                if seconds.parse::<f64>().is_err() {
                    return Err(Refused("a segment has no duration").into());
                }
                out.push_str("#EXTINF:");
                out.push_str(seconds);
                out.push(',');
            }
            "#EXT-X-STREAM-INF" => {
                next_is_playlist = true;
                out.push_str(line);
            }
            "#EXT-X-MEDIA" | "#EXT-X-I-FRAME-STREAM-INF" => {
                push_with_uri(&mut out, tag, value, Child::Playlist, &mut mint)?;
            }
            "#EXT-X-MAP" => push_with_uri(&mut out, tag, value, Child::Map, &mut mint)?,
            "#EXT-X-KEY" if value.trim() == "METHOD=NONE" => out.push_str(line),
            "#EXT-X-KEY" | "#EXT-X-SESSION-KEY" => {
                return Err(Refused("encrypted streams are not supported").into());
            }
            _ => continue,
        }
        out.push('\n');
    }
    Ok(out)
}

/// Only server-generated, signed VOD renditions are added to a master.
pub fn subtitles(text: &str, renditions: &str) -> Result<String, Refused> {
    if renditions.is_empty() {
        return Ok(text.into());
    }
    let mut out = String::new();
    let mut added = false;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            if !added {
                out.push_str(renditions);
                added = true;
            }
            out.push_str("#EXT-X-STREAM-INF:");
            for (key, value) in attributes(value)? {
                if key != "SUBTITLES" {
                    out.push_str(&format!("{key}={value},"));
                }
            }
            out.push_str("SUBTITLES=\"subs\"");
        } else if let Some(value) = line.strip_prefix("#EXT-X-MEDIA:")
            && attributes(value)?.contains(&("TYPE", "SUBTITLES"))
        {
            continue;
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    Ok(out)
}

pub fn webvtt(duration_ms: i64, url: &str) -> String {
    let seconds = duration_ms as f64 / 1000.0;
    let target = seconds.ceil() as i64;
    format!(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{target}\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:{seconds:.3},\n{url}\n#EXT-X-ENDLIST\n"
    )
}

fn segment_kind(uri: &str) -> Child {
    let path = uri.split(['?', '#']).next().unwrap_or_default();
    if path.to_ascii_lowercase().ends_with(".vtt") {
        Child::Text
    } else {
        Child::Segment
    }
}

fn push_with_uri<E: From<Refused>>(
    out: &mut String,
    tag: &str,
    value: &str,
    kind: Child,
    mint: &mut impl FnMut(Child, &str) -> Result<String, E>,
) -> Result<(), E> {
    out.push_str(tag);
    for (index, (name, value)) in attributes(value)?.into_iter().enumerate() {
        out.push(if index == 0 { ':' } else { ',' });
        out.push_str(name);
        out.push('=');
        if name == "URI" {
            let uri = value
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
                .ok_or(Refused("an address is not quoted"))?;
            out.push('"');
            out.push_str(&mint(kind, uri)?);
            out.push('"');
        } else {
            out.push_str(value);
        }
    }
    Ok(())
}

/// Splits `A=1,B="x,y"` at the commas that are outside quotes.
fn attributes(text: &str) -> Result<Vec<(&str, &str)>, Refused> {
    let mut quoted = false;
    let parts = text.split(move |c| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ',' && !quoted
    });
    parts
        .filter(|part| !part.trim().is_empty())
        .map(|part| {
            part.trim()
                .split_once('=')
                .ok_or(Refused("an attribute has no value"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> Result<String, Refused> {
        rewrite(text, |kind, uri| {
            Ok(format!("/signed/{}/{}", kind.kind().as_str(), uri.len()))
        })
    }

    #[test]
    fn every_address_in_a_master_playlist_is_replaced() {
        let text = "#EXTM3U\r\n#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"A, B\",URI=\"s.m3u8?api_key=k\"\r\n\
            #EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=1,URI=\"i.m3u8\"\r\n\
            #EXT-X-STREAM-INF:BANDWIDTH=9,CODECS=\"avc1,mp4a\"\r\nmain.m3u8?ApiKey=k\r\n";
        assert_eq!(
            run(text).unwrap(),
            "#EXTM3U\n#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"A, B\",URI=\"/signed/playlist/16\"\n\
             #EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=1,URI=\"/signed/playlist/6\"\n\
             #EXT-X-STREAM-INF:BANDWIDTH=9,CODECS=\"avc1,mp4a\"\n/signed/playlist/18\n"
        );
    }

    #[test]
    fn segments_maps_and_text_are_told_apart_and_titles_are_dropped() {
        let text = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:3.0, http://media/secret\n0.m4s\n\
            #EXTINF:3,\n1.vtt?x=1\n#EXT-X-ENDLIST\n";
        assert_eq!(
            run(text).unwrap(),
            "#EXTM3U\n#EXT-X-MAP:URI=\"/signed/segment/8\"\n#EXTINF:3.0,\n/signed/segment/5\n\
             #EXTINF:3,\n/signed/text/9\n#EXT-X-ENDLIST\n"
        );
    }

    #[test]
    fn only_a_map_tag_marks_an_initialization_segment() {
        let playlist = "#EXTM3U\n#EXT-X-MAP:URI=\"init?version=2\"\n#EXTINF:1,\ninit\n";
        let mut children = vec![];
        rewrite::<Refused>(playlist, |kind, uri| {
            children.push(kind);
            Ok(uri.to_string())
        })
        .unwrap();
        assert!(children == [Child::Map, Child::Segment]);
    }

    #[test]
    fn unknown_tags_and_comments_disappear() {
        let text = "#EXTM3U\n# note http://media/?api_key=k\n#EXT-X-SESSION-DATA:DATA-ID=\"a\",URI=\"x\"\n\
            #EXT-X-IMAGE-STREAM-INF:URI=\"t\"\n#EXT-X-DATERANGE:X-ASSET-URI=\"y\"\n#EXT-X-VERSION:7\n";
        assert_eq!(run(text).unwrap(), "#EXTM3U\n#EXT-X-VERSION:7\n");
    }

    #[test]
    fn what_cannot_be_rewritten_safely_is_refused() {
        for text in [
            "",
            "<html>",
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n",
            "#EXTM3U\n#EXT-X-MAP:URI=init.mp4\n",
            "#EXTM3U\n#EXTINF:soon,\n0.ts\n",
            "#EXTM3U\n#EXT-X-MEDIA:TYPE\n",
        ] {
            assert!(run(text).is_err(), "{text:?}");
        }
    }
}
