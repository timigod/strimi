//! The few things every client of a service needs.

use std::time::Duration;

use reqwest::{Client, RequestBuilder, Response, StatusCode, redirect::Policy};
use serde::de::DeserializeOwned;

use crate::error::{Error, Result};

pub const TIMEOUT: Duration = Duration::from_secs(20);
const USER_AGENT: &str = concat!("Strimi v", env!("CARGO_PKG_VERSION"));
/// More than any honest answer, and little enough to hold in memory.
const MAX_ANSWER: usize = 16 * 1024 * 1024;

pub fn client() -> Result<Client> {
    build(Client::builder().timeout(TIMEOUT).redirect(Policy::none()))
}

/// A file can take hours. It only has to keep moving.
pub fn download_client() -> Result<Client> {
    build(
        Client::builder()
            .redirect(Policy::none())
            .read_timeout(Duration::from_secs(60)),
    )
}

fn build(builder: reqwest::ClientBuilder) -> Result<Client> {
    builder
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|error| Error::Internal(error.without_url().to_string()))
}

pub async fn send(service: &'static str, request: RequestBuilder) -> Result<Response> {
    let response = request
        .send()
        .await
        .map_err(|error| Error::unreachable(service, error))?;
    check(service, response.status())?;
    Ok(response)
}

pub fn check(service: &'static str, status: StatusCode) -> Result<()> {
    if status.is_success() {
        return Ok(());
    }
    Err(Error::Status {
        service,
        status: status.as_u16(),
    })
}

pub async fn bytes(service: &'static str, mut response: Response) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| Error::unreachable(service, error))?
    {
        if body.len() + chunk.len() > MAX_ANSWER {
            return Err(Error::unexpected(service, "far too much data"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub async fn json<T: DeserializeOwned>(
    service: &'static str,
    request: RequestBuilder,
) -> Result<T> {
    let body = bytes(service, send(service, request).await?).await?;
    // The message of the parser can quote the answer, so only say where it failed.
    serde_json::from_slice(&body)
        .map_err(|error| Error::unexpected(service, format!("JSON at column {}", error.column())))
}
