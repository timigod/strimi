use std::time::{SystemTime, UNIX_EPOCH};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
use jiff::{
    Timestamp, ToSpan,
    civil::{Date, DateTime},
    tz::TimeZone,
};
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

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

/// A 32 byte key in hex, or in either kind of base64.
pub fn decode_key(text: &str) -> Option<[u8; 32]> {
    let plain = text.trim_end_matches('=');
    unhex(text)
        .filter(|bytes| bytes.len() == 32)
        .or_else(|| decode(plain))
        .or_else(|| STANDARD_NO_PAD.decode(plain).ok())?
        .try_into()
        .ok()
}

/// How a time zone is properly written, or none if there is no such zone.
pub fn time_zone(name: &str) -> Option<String> {
    let zone = TimeZone::get(name.trim()).ok()?;
    Some(zone.iana_name()?.to_owned())
}

/// The day it is somewhere. Until four in the morning it is still last night.
pub fn evening(at: i64, zone: &str) -> String {
    let local = Timestamp::from_second(at)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(TimeZone::get(zone).unwrap_or(TimeZone::UTC));
    let day = local.date();
    let day = if local.hour() < 4 {
        day.checked_sub(1.day()).unwrap_or(day)
    } else {
        day
    };
    day.to_string()
}

/// The date it is somewhere, by the clock.
pub fn today(at: i64, zone: &str) -> String {
    Timestamp::from_second(at)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(TimeZone::get(zone).unwrap_or(TimeZone::UTC))
        .date()
        .to_string()
}

/// A day that really exists, written as `2026-12-29`.
pub fn is_day(text: &str) -> bool {
    text.len() == 10
        && text
            .parse::<Date>()
            .is_ok_and(|day| day.to_string() == text)
}

/// Seconds since 1970 for a moment another program wrote down. Without a zone
/// it is taken to be in UTC. None if there is no such moment.
pub fn moment(text: &str) -> Option<i64> {
    let zoned = text.parse::<Timestamp>().ok();
    let at = zoned.or_else(|| {
        let plain = text.parse::<DateTime>().ok()?;
        TimeZone::UTC.to_timestamp(plain).ok()
    });
    Some(at?.as_second())
}

/// Trims what somebody typed, or none if that leaves nothing or too much.
pub fn line(text: &str, max: usize) -> Option<String> {
    let text = text.trim();
    let fits = !text.is_empty() && text.chars().count() <= max;
    (fits && !text.chars().any(char::is_control)).then(|| text.to_owned())
}

/// Seconds since 1970 for the start of a date such as `2026-03-01T10:00:00.123Z`.
pub fn unix_time(date: &str) -> Option<i64> {
    let number = |from: usize, to: usize| date.get(from..to)?.parse::<i64>().ok();
    let marks = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    let bytes = date.as_bytes();
    if !marks.iter().all(|(at, mark)| bytes.get(*at) == Some(mark)) {
        return None;
    }
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Counted from March, so that a leap day comes last.
    let year = if month <= 2 { year - 1 } else { year };
    let month = (month + 9) % 12;
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1;
    let time = number(11, 13)? * 3600 + number(14, 16)? * 60 + number(17, 19)?;
    Some((days - 719_468) * 86_400 + time)
}

/// The same in milliseconds, for telling two moments in one second apart.
pub fn unix_time_ms(date: &str) -> Option<i64> {
    let fraction = date.get(19..).and_then(|rest| rest.strip_prefix('.'));
    let digits = fraction.map(|rest| rest.bytes().take_while(u8::is_ascii_digit).take(3));
    let ms = digits.into_iter().flatten().zip([100, 10, 1]);
    let ms: i64 = ms
        .map(|(digit, worth)| i64::from(digit - b'0') * worth)
        .sum();
    Some(unix_time(date)? * 1000 + ms)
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
    fn dates_become_seconds() {
        for (date, expected) in [
            ("1970-01-01T00:00:00Z", Some(0)),
            ("2000-02-29T12:00:00.1234567Z", Some(951_825_600)),
            ("2026-12-29T10:20:30Z", Some(1_798_539_630)),
            ("2026-13-01T00:00:00Z", None),
            ("yesterday", None),
        ] {
            assert_eq!(unix_time(date), expected, "{date}");
        }
    }

    #[test]
    fn dates_keep_their_milliseconds() {
        for (date, expected) in [
            ("1970-01-01T00:00:01.2345678Z", Some(1_234)),
            ("1970-01-01T00:00:01.5Z", Some(1_500)),
            ("1970-01-01T00:00:01Z", Some(1_000)),
            ("never", None),
        ] {
            assert_eq!(unix_time_ms(date), expected, "{date}");
        }
    }

    #[test]
    fn moments_have_to_exist() {
        for (text, expected) in [
            ("2026-12-29T10:20:30.1234567Z", Some(1_798_539_630)),
            ("2026-12-29T11:20:30+01:00", Some(1_798_539_630)),
            ("2026-12-29T10:20:30.1234567", Some(1_798_539_630)),
            ("2026-02-30T10:20:30Z", None),
            ("2026-12-29T25:20:30", None),
            ("yesterday", None),
        ] {
            assert_eq!(moment(text), expected, "{text}");
        }
    }

    #[test]
    fn a_late_film_belongs_to_the_evening_before() {
        // 02:30 in London, and 21:30 the day before in New York.
        let at = unix_time("2026-01-10T02:30:00Z").unwrap();
        assert_eq!(evening(at, "Europe/London"), "2026-01-09");
        assert_eq!(evening(at, "America/New_York"), "2026-01-09");
        assert_eq!(evening(at, "Asia/Tokyo"), "2026-01-10");
        assert_eq!(evening(at, "Nowhere/Else"), "2026-01-09");
        assert_eq!(today(at, "Europe/London"), "2026-01-10");
        assert_eq!(today(at, "America/New_York"), "2026-01-09");
    }

    #[test]
    fn zones_and_days_have_to_exist() {
        assert_eq!(time_zone("africa/lagos").as_deref(), Some("Africa/Lagos"));
        assert_eq!(time_zone("UTC").as_deref(), Some("UTC"));
        for name in ["", "Mars/Base", "+01:00", "../etc/passwd"] {
            assert_eq!(time_zone(name), None, "{name}");
        }
        assert!(is_day("2024-02-29"));
        for day in ["2026-02-29", "2026-2-1", "20260201", "2026-02-01T10:00"] {
            assert!(!is_day(day), "{day}");
        }
    }

    #[test]
    fn keys_can_be_written_three_ways() {
        let key = [251; 32];
        for text in [
            hex(&key),
            encode(&key),
            base64::engine::general_purpose::STANDARD.encode(key),
        ] {
            assert_eq!(decode_key(&text), Some(key), "{text}");
        }
        assert_eq!(decode_key("too short"), None);
    }

    #[test]
    fn hex_goes_both_ways() {
        assert_eq!(unhex(&hex(&[0, 9, 255])), Some(vec![0, 9, 255]));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("+1"), None);
    }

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
