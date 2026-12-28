use std::sync::Arc;

use axum::{Json, extract::State, http::HeaderMap};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{
    app::App,
    error::{Error, Result},
    util::now,
};

/// The same shape as `Preferences` in `packages/core/src/subtitles.ts`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub theme: Theme,
    pub subtitles: Subtitles,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Dark,
    Light,
    #[default]
    System,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Subtitles {
    pub size: Size,
    pub weight: Weight,
    pub backdrop: Backdrop,
    /// How far above the bottom of the picture, in percent of its height.
    pub lift: u8,
}

impl Default for Subtitles {
    fn default() -> Self {
        Self {
            size: Size::default(),
            weight: Weight::default(),
            backdrop: Backdrop::default(),
            lift: 4,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub enum Size {
    S,
    #[default]
    M,
    L,
    #[serde(rename = "XL")]
    Xl,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Weight {
    #[default]
    Regular,
    Bold,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Backdrop {
    #[default]
    Shadow,
    Pill,
}

pub const MAX_LIFT: u8 = 30;

pub async fn show(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Preferences>> {
    let session = app.require_session(&headers).await?;
    let saved: Option<String> = app
        .db
        .read(move |db| {
            Ok(db
                .query_row(
                    "SELECT preferences_json FROM user_preferences WHERE user_id = ?1",
                    [session.user_id],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .await?;
    // A shape from another version falls back to the defaults.
    let preferences = saved
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default();
    Ok(Json(preferences))
}

pub async fn save(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(preferences): Json<Preferences>,
) -> Result<Json<Preferences>> {
    let session = app.require_session(&headers).await?;
    if preferences.subtitles.lift > MAX_LIFT {
        return Err(Error::bad_request(
            "bad_lift",
            "Subtitles cannot sit that high.",
        ));
    }
    let json =
        serde_json::to_string(&preferences).map_err(|error| Error::Internal(error.to_string()))?;
    app.db
        .write(move |db| {
            db.execute(
                "INSERT INTO user_preferences (user_id, preferences_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT (user_id) DO UPDATE SET preferences_json = excluded.preferences_json,
                   updated_at = excluded.updated_at",
                params![session.user_id, json, now()],
            )?;
            Ok(())
        })
        .await?;
    Ok(Json(preferences))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_match_the_web_app() {
        let shared = include_str!("../../../packages/core/test/default-preferences.json");
        let shared: serde_json::Value = serde_json::from_str(shared).unwrap();
        assert_eq!(
            serde_json::to_value(Preferences::default()).unwrap(),
            shared
        );
    }
}
