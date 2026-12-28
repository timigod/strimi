//! Signed stream URLs: `/stream/v1/{kid}/{lease}/{generation}/{handle}/{exp}/{tag}/{leaf}`.

use hmac::{Hmac, KeyInit, Mac};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::{
    error::Result,
    util::{encode, is_url_safe, now, random_bytes},
};

pub const STREAM_PREFIX: &str = "/stream/v1/";

#[derive(Clone)]
pub struct SigningKey {
    pub kid: String,
    secret: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamPath {
    pub kid: String,
    pub lease_id: String,
    pub generation: i64,
    pub handle: String,
    pub expires_at: i64,
    pub tag: String,
    pub leaf: String,
}

impl StreamPath {
    /// Accepts only the exact form Strimi writes: no query, no escapes, no spare parts.
    pub fn parse(path: &str) -> Option<Self> {
        let parts: Vec<&str> = path.strip_prefix(STREAM_PREFIX)?.split('/').collect();
        let [kid, lease_id, generation, handle, expires_at, tag, leaf] = parts[..] else {
            return None;
        };
        let (stem, extension) = leaf.split_once('.')?;
        let safe = is_url_safe(kid, 32)
            && is_url_safe(lease_id, 32)
            && is_url_safe(handle, 32)
            && is_url_safe(tag, 64)
            && is_url_safe(stem, 32)
            && is_url_safe(extension, 8);
        safe.then_some(())?;
        Some(Self {
            kid: kid.into(),
            lease_id: lease_id.into(),
            generation: canonical_number(generation)?,
            handle: handle.into(),
            expires_at: canonical_number(expires_at)?,
            tag: tag.into(),
            leaf: leaf.into(),
        })
    }

    pub fn extension(&self) -> &str {
        self.leaf.rsplit('.').next().unwrap_or_default()
    }
}

/// One number has one spelling, so `+1` and `01` are not other names for `1`.
fn canonical_number(text: &str) -> Option<i64> {
    let number: i64 = text.parse().ok()?;
    (number >= 0 && number.to_string() == text).then_some(number)
}

impl SigningKey {
    fn mac(&self, parts: &[&str]) -> Vec<u8> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).expect("any length is valid");
        for part in parts {
            // The length keeps ("ab", "c") and ("a", "bc") apart.
            mac.update(&(part.len() as u64).to_be_bytes());
            mac.update(part.as_bytes());
        }
        mac.finalize().into_bytes().to_vec()
    }

    fn tag(&self, lease: &str, generation: i64, handle: &str, exp: i64, leaf: &str) -> String {
        encode(&self.mac(&[
            "strimi-stream-v1",
            &self.kid,
            lease,
            &generation.to_string(),
            handle,
            &exp.to_string(),
            leaf,
        ]))
    }

    /// The same upstream path always gets the same handle within a generation,
    /// so fetching a playlist twice does not mint its segments twice.
    pub fn handle(&self, lease: &str, generation: i64, upstream_path: &str) -> String {
        let mac = self.mac(&[
            "strimi-handle-v1",
            lease,
            &generation.to_string(),
            upstream_path,
        ]);
        encode(&mac[..15])
    }

    pub fn url(&self, lease: &str, generation: i64, handle: &str, exp: i64, leaf: &str) -> String {
        let tag = self.tag(lease, generation, handle, exp, leaf);
        format!(
            "{STREAM_PREFIX}{}/{lease}/{generation}/{handle}/{exp}/{tag}/{leaf}",
            self.kid
        )
    }

    pub fn verifies(&self, path: &StreamPath) -> bool {
        let expected = self.tag(
            &path.lease_id,
            path.generation,
            &path.handle,
            path.expires_at,
            &path.leaf,
        );
        expected.as_bytes().ct_eq(path.tag.as_bytes()).into()
    }
}

pub fn find_key(db: &Connection, kid: &str) -> Result<Option<SigningKey>> {
    Ok(db
        .prepare_cached("SELECT secret FROM signing_keys WHERE kid = ?1")?
        .query_row([kid], |row| {
            Ok(SigningKey {
                kid: kid.into(),
                secret: row.get(0)?,
            })
        })
        .optional()?)
}

/// The key new leases are signed with, made on first use.
pub fn active_key(db: &Connection) -> Result<SigningKey> {
    let found = db
        .query_row(
            "SELECT kid, secret FROM signing_keys WHERE retired_at IS NULL
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
            [],
            |row| {
                Ok(SigningKey {
                    kid: row.get(0)?,
                    secret: row.get(1)?,
                })
            },
        )
        .optional()?;
    match found {
        Some(key) => Ok(key),
        None => create_key(db),
    }
}

fn create_key(db: &Connection) -> Result<SigningKey> {
    let key = SigningKey {
        kid: encode(&random_bytes::<6>()),
        secret: random_bytes::<32>().to_vec(),
    };
    db.execute(
        "INSERT INTO signing_keys (kid, secret, created_at) VALUES (?1, ?2, ?3)",
        params![key.kid, key.secret, now()],
    )?;
    Ok(key)
}

/// Starts signing with a new key. URLs already handed out keep working unless
/// `drop_old` is set, which ends every current stream at once.
pub fn rotate_key(db: &Connection, drop_old: bool) -> Result<SigningKey> {
    if drop_old {
        db.execute("DELETE FROM signing_keys", [])?;
    } else {
        db.execute(
            "UPDATE signing_keys SET retired_at = ?1 WHERE retired_at IS NULL",
            [now()],
        )?;
    }
    create_key(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SigningKey {
        SigningKey {
            kid: "k1".into(),
            secret: vec![7; 32],
        }
    }

    #[test]
    fn a_signed_url_verifies_and_every_changed_part_does_not() {
        let url = key().url("lease", 3, "handle", 99, "seg.ts");
        let path = StreamPath::parse(&url).unwrap();
        assert!(key().verifies(&path));

        type Change = fn(&mut StreamPath);
        let changes: [Change; 6] = [
            |p| p.lease_id = "other".into(),
            |p| p.generation = 4,
            |p| p.handle = "handlf".into(),
            |p| p.expires_at = 100,
            |p| p.leaf = "seg.m4s".into(),
            |p| p.tag = p.tag.to_lowercase(),
        ];
        for change in changes {
            let mut altered = path.clone();
            change(&mut altered);
            assert!(!key().verifies(&altered), "{altered:?}");
        }
        let other = SigningKey {
            kid: "k1".into(),
            secret: vec![8; 32],
        };
        assert!(!other.verifies(&path));
    }

    #[test]
    fn only_the_canonical_form_parses() {
        let good = key().url("lease", 3, "handle", 99, "seg.ts");
        assert!(StreamPath::parse(&good).is_some());
        for bad in [
            format!("{good}?x=1"),
            format!("{good}/"),
            good.replace("/3/", "/03/"),
            good.replace("/3/", "/+3/"),
            good.replace("/99/", "/-99/"),
            good.replace("lease", "le%61se"),
            good.replace("lease", "../lease"),
            good.replace("seg.ts", "seg"),
            good.replace("seg.ts", "seg.ts.m3u8"),
            good.replace("/v1/", "/v2/"),
        ] {
            assert!(StreamPath::parse(&bad).is_none(), "{bad}");
        }
    }
}
