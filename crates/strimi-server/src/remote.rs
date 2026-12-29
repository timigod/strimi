//! Asks the other programs an owner may have set up: the catalog, the ones that
//! fetch films and shows, and the bridges. Their addresses and keys stay here.

use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use axum::http::{Method, StatusCode, header};
use reqwest::{Client, Response, redirect::Policy};
use serde::de::DeserializeOwned;
use serde_json::Value;
use url::Url;

use crate::{
    config::Secret,
    error::{Error, Result},
};

pub const TIMEOUT: Duration = Duration::from_secs(12);
const MAX_ANSWER: usize = 64 * 1024 * 1024;

pub const UNAVAILABLE: Error = Error::new(
    StatusCode::BAD_GATEWAY,
    "service_unavailable",
    "Strimi could not load this right now. Try again.",
);

/// Where a program wants its key.
#[derive(Clone, Debug)]
pub enum Key {
    Header(&'static str, Secret),
    Query(&'static str, Secret),
    None,
}

#[derive(Clone)]
pub struct Remote {
    /// What the log calls it.
    name: &'static str,
    client: Client,
    base: Url,
    key: Key,
}

#[derive(Debug)]
pub struct Answer {
    pub status: StatusCode,
    pub body: Value,
    /// How long it wants to be left alone.
    pub retry_after: Option<i64>,
}

/// No answer came.
#[derive(Debug)]
pub struct Silence {
    /// Whether the request may have arrived all the same.
    pub may_have_arrived: bool,
}

pub fn client() -> Result<Client> {
    Ok(Client::builder()
        // A redirect could lead anywhere, and would carry the key there.
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .build()?)
}

impl Remote {
    pub fn new(name: &'static str, client: &Client, base: Url, key: Key) -> Self {
        Self {
            name,
            client: client.clone(),
            base,
            key,
        }
    }

    /// Sends one request and returns whatever it answered. `path` never starts
    /// with a slash, so that it stays below the address it was given.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
        timeout: Duration,
    ) -> Result<Answer, Silence> {
        let failed = |may_have_arrived, reason: &str| {
            eprintln!("{} did not answer: {reason}", self.name);
            Silence { may_have_arrived }
        };
        let mut url = self
            .base
            .join(path)
            .map_err(|_| failed(false, "a bad address"))?;
        let mut pairs = query.to_vec();
        if let Key::Query(name, Secret(key)) = &self.key {
            pairs.push((name, key));
        }
        if !pairs.is_empty() {
            let pairs: Vec<String> = pairs
                .iter()
                .map(|(name, value)| format!("{}={}", percent(name), percent(value)))
                .collect();
            url.set_query(Some(&pairs.join("&")));
        }
        let mut request = self.client.request(method, url).timeout(timeout);
        if let Key::Header(name, Secret(key)) = &self.key {
            request = request.header(*name, key);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(|error| {
            // An address can carry a key, so it is never written down.
            failed(!error.is_connect(), &error.without_url().to_string())
        })?;
        let status = response.status();
        let retry_after = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()?.parse().ok());
        let text = read(response)
            .await
            .map_err(|reason| failed(true, &reason))?;
        Ok(Answer {
            status,
            body: serde_json::from_slice(&text).unwrap_or(Value::Null),
            retry_after,
        })
    }

    /// The same, for when only a good answer is of any use.
    pub async fn call(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Value> {
        let answer = self.send(method, path, query, body, TIMEOUT).await;
        let answer = answer.map_err(|_| UNAVAILABLE)?;
        if !answer.status.is_success() {
            eprintln!("{} answered {}", self.name, answer.status);
            return Err(UNAVAILABLE);
        }
        Ok(answer.body)
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        let body = self.call(Method::GET, path, query, None).await?;
        serde_json::from_value(body).map_err(|error| {
            // Only where it went wrong. The answer itself may name people.
            eprintln!(
                "{} answered in an unknown shape: {:?}",
                self.name,
                error.classify()
            );
            UNAVAILABLE
        })
    }

    /// Something already gone is no error.
    pub async fn delete(&self, path: &str, query: &[(&str, &str)]) -> Result<()> {
        let answer = self
            .send(Method::DELETE, path, query, None, TIMEOUT)
            .await
            .map_err(|_| UNAVAILABLE)?;
        if answer.status.is_success() || answer.status == StatusCode::NOT_FOUND {
            return Ok(());
        }
        eprintln!("{} answered {}", self.name, answer.status);
        Err(UNAVAILABLE)
    }
}

/// Writes everything but plain letters and digits in code. Some of these
/// programs refuse a query that has a plus or a star in it.
pub fn percent(text: &str) -> String {
    use std::fmt::Write;
    text.bytes().fold(String::new(), |mut coded, byte| {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            coded.push(char::from(byte));
        } else {
            let _ = write!(coded, "%{byte:02X}");
        }
        coded
    })
}

async fn read(mut response: Response) -> Result<Vec<u8>, String> {
    let mut text = Vec::new();
    while let Some(part) = response
        .chunk()
        .await
        .map_err(|error| error.without_url().to_string())?
    {
        if text.len() + part.len() > MAX_ANSWER {
            return Err("the answer is too long".into());
        }
        text.extend_from_slice(&part);
    }
    Ok(text)
}

/// Remembers answers for a while, and never more than so many.
pub struct Cache<K, V> {
    life: Duration,
    room: usize,
    rows: Mutex<HashMap<K, (Instant, V)>>,
}

impl<K: Eq + Hash + Clone, V: Clone> Cache<K, V> {
    pub fn new(life: Duration, room: usize) -> Self {
        Self {
            life,
            room,
            rows: Mutex::default(),
        }
    }

    fn rows(&self) -> std::sync::MutexGuard<'_, HashMap<K, (Instant, V)>> {
        self.rows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self, key: &K) -> Option<V> {
        let rows = self.rows();
        let (until, value) = rows.get(key)?;
        (*until > Instant::now()).then(|| value.clone())
    }

    pub fn put(&self, key: K, value: V) {
        self.put_for(key, value, self.life);
    }

    pub fn put_for(&self, key: K, value: V, life: Duration) {
        let mut rows = self.rows();
        let now = Instant::now();
        if rows.len() >= self.room && !rows.contains_key(&key) {
            rows.retain(|_, (until, _)| *until > now);
            let first = rows
                .iter()
                .min_by_key(|(_, (until, _))| *until)
                .map(|(key, _)| key.clone());
            if let Some(first) = first.filter(|_| rows.len() >= self.room) {
                rows.remove(&first);
            }
        }
        rows.insert(key, (now + life, value));
    }

    /// Takes one out, so that it can only be used once.
    pub fn take(&self, key: &K) -> Option<V> {
        let (until, value) = self.rows().remove(key)?;
        (until > Instant::now()).then_some(value)
    }

    pub fn clear(&self) {
        self.rows().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_is_written_in_code() {
        assert_eq!(
            percent("What's up? (1+1) *"),
            "What%27s%20up%3F%20%281%2B1%29%20%2A"
        );
        assert_eq!(percent("Amélie-2_0.~"), "Am%C3%A9lie-2_0.~");
    }

    #[test]
    fn a_cache_forgets_the_oldest_first() {
        let cache = Cache::new(Duration::from_secs(60), 2);
        cache.put_for("old", 0, Duration::ZERO);
        assert_eq!(cache.get(&"old"), None);
        cache.put("a", 1);
        cache.put("b", 2);
        cache.put("c", 3);
        assert_eq!((cache.get(&"a"), cache.get(&"c")), (None, Some(3)));
        assert_eq!((cache.take(&"c"), cache.take(&"c")), (Some(3), None));
        cache.clear();
        assert_eq!(cache.get(&"b"), None);
    }
}
