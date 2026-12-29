//! What a title is called between programs: a film or a show, and its number.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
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

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "movie" => Some(Self::Movie),
            "tv" => Some(Self::Tv),
            _ => None,
        }
    }
}

/// Films and shows are numbered apart, so the number alone is not enough.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Title {
    pub media_type: MediaType,
    pub tmdb_id: i64,
}

pub const BAD_TITLE: Error = Error::bad_request("bad_title", "That is not a title.");

pub fn is_tmdb_id(id: i64) -> bool {
    (1..1_000_000_000).contains(&id)
}

impl Title {
    pub fn new(media_type: MediaType, tmdb_id: i64) -> Result<Self> {
        let title = Self {
            media_type,
            tmdb_id,
        };
        is_tmdb_id(tmdb_id).then_some(title).ok_or(BAD_TITLE)
    }

    /// From the two parts of an address, such as `movie` and `603`.
    pub fn parse(media_type: &str, tmdb_id: &str) -> Result<Self> {
        let media_type = MediaType::parse(media_type).ok_or(BAD_TITLE)?;
        let title = Self::new(media_type, tmdb_id.parse().map_err(|_| BAD_TITLE)?)?;
        // One title has one address.
        let same = title.tmdb_id.to_string() == tmdb_id;
        same.then_some(title).ok_or(BAD_TITLE)
    }

    pub fn is_movie(self) -> bool {
        self.media_type == MediaType::Movie
    }

    /// `movie:603`, which is how the bridges name one.
    pub fn key(self) -> String {
        format!("{}:{}", self.media_type.as_str(), self.tmdb_id)
    }
}
