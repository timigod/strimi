//! Slows down anybody who tries something far too often. Kept in memory, per
//! address, and wide enough that nobody using the app ever notices.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use axum::{
    extract::{Request, State},
    http::{Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::{app::App, devices::address_of, error::Error};

/// More addresses than this at once, and the quietest are forgotten.
const ROOM: usize = 20_000;

const TOO_MANY: Error = Error::new(
    StatusCode::TOO_MANY_REQUESTS,
    "rate_limited",
    "Too many tries. Wait a minute and try again.",
);

/// The routes that are counted, each with its share of the limit. The ones that
/// guess at a code or change an account get a quarter of it.
const GROUPS: &[(&str, f64)] = &[
    ("/passkeys/", 1.0),
    ("/session", 1.0),
    ("/auth/device/start", 0.025),
    ("/auth/device/approve", 0.025),
    ("/auth/device/poll", 1.0),
    ("/requests", 1.0),
    ("/owner/media/remove", 0.25),
    ("/connect/quick-connect", 0.25),
    ("/connect/app-login", 0.25),
];

/// Every address has a bucket for each group. A write takes one drop, and the
/// bucket fills up again over a minute.
#[derive(Default)]
pub struct Buckets(Mutex<HashMap<(usize, IpAddr), (f64, Instant)>>);

impl Buckets {
    fn take(&self, bucket: (usize, IpAddr), size: f64, now: Instant) -> bool {
        let mut buckets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let filled = |(left, at): (f64, Instant), size: f64| {
            let since = now.saturating_duration_since(at).as_secs_f64();
            (left + since / 60.0 * size).min(size)
        };
        if buckets.len() >= ROOM && !buckets.contains_key(&bucket) {
            // Whoever has been quiet for a minute starts afresh anyway.
            buckets.retain(|_, (_, at)| now.saturating_duration_since(*at).as_secs() < 60);
            if buckets.len() >= ROOM {
                buckets.clear();
            }
        }
        let left = buckets
            .get(&bucket)
            .map_or(size, |last| filled(*last, size));
        let enough = left >= 1.0;
        buckets.insert(bucket, (if enough { left - 1.0 } else { left }, now));
        enough
    }
}

/// One home on IPv6 has a whole /64 to itself, so that counts as one address.
fn home(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(ip) => {
            let bits = u128::from(ip) >> 64 << 64;
            IpAddr::V6(bits.into())
        }
    }
}

pub async fn check(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let limit = f64::from(app.config.services.rate_limit);
    // Both browser forms and JSON approvals spend the same allowance.
    let path = match request.uri().path() {
        "/pair" => "/auth/device/approve",
        path => path,
    };
    let reads = matches!(*request.method(), Method::GET | Method::HEAD);
    let group = GROUPS.iter().position(|(start, _)| path.starts_with(start));
    let ip = address_of(request.extensions(), request.headers());
    if let (false, Some(group), Some(ip)) = (reads || limit == 0.0, group, ip) {
        let size = (limit * GROUPS[group].1).max(1.0);
        if !app.buckets.take((group, home(ip)), size, Instant::now()) {
            let mut response = TOO_MANY.into_response();
            let wait = header::HeaderValue::from_static("60");
            response.headers_mut().insert(header::RETRY_AFTER, wait);
            return response;
        }
    }
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_bucket_empties_and_fills_again() {
        let buckets = Buckets::default();
        let ip = home("2001:db8::1".parse().unwrap());
        assert_eq!(ip, home("2001:db8::ffff:2".parse().unwrap()));
        let start = Instant::now();
        assert!((0..4).all(|_| buckets.take((0, ip), 4.0, start)));
        assert!(!buckets.take((0, ip), 4.0, start));
        assert!(buckets.take((1, ip), 4.0, start), "another group");
        let other = home("203.0.113.9".parse().unwrap());
        assert!(buckets.take((0, other), 4.0, start), "another address");
        let later = start + Duration::from_secs(15);
        assert!(buckets.take((0, ip), 4.0, later));
        assert!(!buckets.take((0, ip), 4.0, later));
    }
}
