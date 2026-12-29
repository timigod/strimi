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
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub theme: Theme,
    #[serde(default = "default_auto_play_next", rename = "autoPlayNext")]
    pub auto_play_next: bool,
    pub subtitles: Subtitles,
}

const fn default_auto_play_next() -> bool {
    true
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            auto_play_next: default_auto_play_next(),
            subtitles: Subtitles::default(),
        }
    }
}

// Older clients only send theme and subtitles. Keep an explicit Off on file.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Save {
    #[serde(default)]
    theme: Theme,
    #[serde(default)]
    subtitles: Subtitles,
    auto_play_next: Option<bool>,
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
    Ok(Json(
        app.db.read(move |db| saved(db, &session.user_id)).await?,
    ))
}

fn saved(db: &rusqlite::Connection, user: &str) -> Result<Preferences> {
    let text: Option<String> = db
        .query_row(
            "SELECT preferences_json FROM user_preferences WHERE user_id = ?1",
            [user],
            |row| row.get(0),
        )
        .optional()?;
    Ok(text
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

pub async fn save(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(preferences): Json<Save>,
) -> Result<Json<Preferences>> {
    let session = app.require_session(&headers).await?;
    if preferences.subtitles.lift > MAX_LIFT {
        return Err(Error::bad_request(
            "bad_lift",
            "Subtitles cannot sit that high.",
        ));
    }
    let linked = session
        .upstream_user_id
        .as_deref()
        .and_then(crate::util::upstream_id);
    let turn = app
        .turns
        .wait(format!(
            "preferences:{}",
            linked.as_ref().unwrap_or(&session.user_id)
        ))
        .await;
    let (preferences, changed) = app
        .db
        .write(move |db| {
            let previous = saved(db, &session.user_id)?.auto_play_next;
            let preferences = Preferences {
                theme: preferences.theme,
                subtitles: preferences.subtitles,
                auto_play_next: preferences.auto_play_next.unwrap_or(previous),
            };
            let json = serde_json::to_string(&preferences)
                .map_err(|error| Error::Internal(error.to_string()))?;
            db.execute(
                "INSERT INTO user_preferences (user_id, preferences_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT (user_id) DO UPDATE SET preferences_json = excluded.preferences_json,
                   updated_at = excluded.updated_at",
                params![session.user_id, json, now()],
            )?;
            let changed = preferences.auto_play_next != previous;
            Ok((preferences, changed))
        })
        .await?;
    if changed && let (Some(id), Some(upstream)) = (linked, app.upstream.clone()) {
        let enabled = preferences.auto_play_next;
        tokio::spawn(async move {
            let _turn = turn;
            let sync = upstream.set_auto_play_next(&id, enabled);
            if !matches!(
                tokio::time::timeout(std::time::Duration::from_secs(2), sync).await,
                Ok(Ok(()))
            ) {
                eprintln!("could not sync the next episode preference");
            }
        });
    }
    Ok(Json(preferences))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_match_the_web_app() {
        let shared = include_str!("../../../packages/core/test/default-preferences.json");
        let mut shared: serde_json::Value = serde_json::from_str(shared).unwrap();
        shared
            .as_object_mut()
            .unwrap()
            .entry("autoPlayNext")
            .or_insert(true.into());
        assert_eq!(
            serde_json::to_value(Preferences::default()).unwrap(),
            shared
        );
    }
}
