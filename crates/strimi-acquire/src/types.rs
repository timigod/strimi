//! Small types that every other module shares.

use std::{
    fmt,
    future::Future,
    pin::Pin,
    str::FromStr,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Deserialize;
use url::Url;

pub const MIB: u64 = 1024 * 1024;
pub const GIB: u64 = 1024 * MIB;
/// One day in seconds.
pub const DAY: i64 = 86_400;

/// A season and an episode, in the numbering of the catalogue.
pub type EpisodeKey = (u32, u32);

/// The future of a trait method that has to work behind `dyn`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Unix seconds. Tests pass their own, so that a week can go by at once.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
            })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MediaType {
    Movie,
    Tv,
}

impl MediaType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Tv => "tv",
        }
    }
}

impl fmt::Display for MediaType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MediaType {
    type Err = crate::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "movie" => Ok(Self::Movie),
            "tv" => Ok(Self::Tv),
            other => Err(crate::Error::Internal(format!("media type {other:?}"))),
        }
    }
}

/// How the catalogues know a title.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderIds {
    pub tmdb: Option<i64>,
    pub tvdb: Option<i64>,
    /// With or without the `tt` in front.
    pub imdb: Option<String>,
}

impl ProviderIds {
    pub fn tmdb(id: i64) -> Self {
        Self {
            tmdb: Some(id),
            ..Self::default()
        }
    }

    /// `tt0133093`, `0133093` and `133093` are the same title.
    pub fn imdb_number(&self) -> Option<u64> {
        let digits = self.imdb.as_deref()?.trim();
        let digits = digits
            .strip_prefix("tt")
            .or_else(|| digits.strip_prefix("TT"))
            .unwrap_or(digits);
        digits.parse().ok().filter(|number| *number > 0)
    }

    pub fn is_empty(&self) -> bool {
        self.tmdb.is_none() && self.tvdb.is_none() && self.imdb_number().is_none()
    }

    fn compare(&self, other: &Self) -> [Option<bool>; 3] {
        fn same<T: PartialEq>(a: Option<T>, b: Option<T>) -> Option<bool> {
            Some(a? == b?)
        }
        [
            same(self.tmdb, other.tmdb),
            same(self.tvdb, other.tvdb),
            same(self.imdb_number(), other.imdb_number()),
        ]
    }

    /// One id that both know and that differs is enough.
    pub fn conflicts_with(&self, other: &Self) -> bool {
        self.compare(other).contains(&Some(false))
    }

    pub fn agrees_with(&self, other: &Self) -> bool {
        !self.conflicts_with(other) && self.compare(other).contains(&Some(true))
    }
}

/// A key or token. It prints as `[hidden]`, so it cannot reach a log by accident.
#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Call this only where the value goes on the wire.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[hidden]")
    }
}

/// The address of a service the owner set up. It prints without the parts that
/// can hold a password or a key.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct ServiceUrl(Url);

impl ServiceUrl {
    pub fn url(&self) -> &Url {
        &self.0
    }

    /// Encrypted on the way, or never on a network at all.
    pub fn is_private(&self) -> bool {
        let on_this_machine = match self.0.host() {
            Some(url::Host::Domain(name)) => name == "localhost",
            Some(url::Host::Ipv4(address)) => address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        };
        self.0.scheme() == "https" || (self.0.scheme() == "http" && on_this_machine)
    }

    pub(crate) fn join(&self, segments: &[&str]) -> Url {
        let mut url = self.0.clone();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(segments);
        }
        url
    }
}

impl FromStr for ServiceUrl {
    type Err = crate::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let url = Url::parse(value)
            .map_err(|error| crate::Error::Config(format!("a service address: {error}")))?;
        Ok(Self(url))
    }
}

impl fmt::Debug for ServiceUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let host = self.0.host_str().unwrap_or_default();
        write!(f, "{}://{host}", self.0.scheme())?;
        match self.0.port() {
            Some(port) => write!(f, ":{port}"),
            None => Ok(()),
        }
    }
}

/// Where a release can be fetched. Feeds put the owner's key in it.
#[derive(Clone, PartialEq, Eq)]
pub struct Link(String);

impl Link {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_magnet(&self) -> bool {
        self.0
            .get(..7)
            .is_some_and(|start| start.eq_ignore_ascii_case("magnet:"))
    }
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[hidden]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_never_print() {
        let url: ServiceUrl = "http://owner:pass@nas.example:8080/secret?apikey=key"
            .parse()
            .unwrap();
        let printed = format!("{:?} {url:?} {:?}", Secret::new("key"), Link::new("key"));
        assert_eq!(printed, "[hidden] http://nas.example:8080 [hidden]");
    }

    #[test]
    fn plain_http_is_private_only_on_this_machine() {
        let private = |url: &str| url.parse::<ServiceUrl>().unwrap().is_private();
        assert!(private("https://cloud.example/v1"));
        assert!(private("http://127.0.0.1:9000"));
        assert!(private("http://localhost"));
        assert!(!private("http://cloud.example/v1"));
    }

    #[test]
    fn one_different_id_is_a_conflict_even_when_another_agrees() {
        let known = ProviderIds {
            tmdb: Some(1),
            tvdb: Some(2),
            imdb: Some("tt0000003".into()),
        };
        let same_imdb = ProviderIds {
            imdb: Some("3".into()),
            ..ProviderIds::default()
        };
        assert!(known.agrees_with(&same_imdb));
        let mixed = ProviderIds {
            tvdb: Some(9),
            ..known.clone()
        };
        assert!(known.conflicts_with(&mixed));
        assert!(!known.agrees_with(&mixed));
        assert!(!known.agrees_with(&ProviderIds::default()));
        assert!(!known.conflicts_with(&ProviderIds::default()));
    }
}
