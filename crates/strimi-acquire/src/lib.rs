#![forbid(unsafe_code)]
//! Finds, fetches, files and retires films and shows for Strimi.
//!
//! No indexers are bundled. The owner of a server points it at
//! services they already have, all of which speak a public protocol:
//!
//! | Module | What it does |
//! | --- | --- |
//! | [`feeds`] | Searches Newznab and Torznab feeds |
//! | [`parser`], [`scoring`] | Reads a release name, refuses the wrong title, ranks the rest |
//! | [`transfers`] | Hands work to SABnzbd, or to a cloud service that answers over HTTPS |
//! | [`importer`] | Files a finished download with hard links and `.nfo` files |
//! | [`subtitles`] | Finds a subtitle file when there is none beside the video |
//! | [`retention`] | Keeps the disk between two waterlines and fetches the next season early |
//! | [`db`], [`engine`] | Remembers all of it in SQLite and moves it forward one tick at a time |
//!
//! A decision that depends only on its input is a plain function with no clock
//! and no network in it. The [`engine`] is the only place that joins them up.

//!
//! # Host contract
//!
//! Build an [`AcquireConfig`] from server-side JSON. Feed URLs include the
//! API endpoint, the cloud URL ends at `/v1/api`, and both anime endpoints
//! are supplied by the owner. Local test servers may use loopback HTTP.
//! Pass a SQLite connection and implementations of [`engine::Metadata`] and
//! [`engine::Library`] to [`AcquireEngine::new`]. Use one writer per database.
//! Keep this instance between ticks to preserve feed cooldowns. Call
//! [`AcquireEngine::tick`] on a dedicated worker and inspect its report for
//! individual service errors. Cancellation takes effect locally at once and
//! is reconciled with remote jobs on the next pass.
//!
//! Retention is off by default. For execution, return only verified files
//! and complete viewer snapshots from the library, with canonical absolute
//! paths on the staging volume. An omitted snapshot disables all deletions.
//! Hard links with another surviving name reclaim zero bytes.

pub mod config;
pub mod db;
pub mod engine;
pub mod error;
pub mod feeds;
mod http;
pub mod importer;
mod languages;
mod media;
pub mod parser;
pub mod retention;
pub mod scoring;
pub mod subtitles;
pub mod transfers;
pub mod types;

pub use config::AcquireConfig;
pub use engine::AcquireEngine;
pub use error::{Error, Result};
pub use media::contains_video;
