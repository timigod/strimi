use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs().cast_signed())
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the operating system must provide random bytes");
    bytes
}

/// An unguessable 128 bit identifier that is safe in a URL.
pub fn random_id() -> String {
    encode(&random_bytes::<16>())
}

pub fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

pub fn sha256(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

/// The only characters Strimi puts in its own identifiers and URL parts.
pub fn is_url_safe(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// One spelling for a user of the media server, which writes the same id with
/// dashes and without, or none if this cannot be one.
pub fn upstream_id(text: &str) -> Option<String> {
    let plain = text.replace('-', "").to_ascii_lowercase();
    if plain.len() == 32 && plain.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(plain);
    }
    is_url_safe(text, 64).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_user_has_one_id() {
        let plain = "eefd153e8d774a98945ea6cff3379038";
        for (text, expected) in [
            (plain, Some(plain)),
            ("EEFD153E-8D77-4A98-945E-A6CFF3379038", Some(plain)),
            ("jf-alice", Some("jf-alice")),
            ("", None),
            ("a/../b", None),
            ("a&userId=b", None),
        ] {
            assert_eq!(upstream_id(text).as_deref(), expected, "{text}");
        }
    }
}
