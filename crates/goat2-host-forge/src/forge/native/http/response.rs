use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::header::{self, HeaderMap};

use super::types::ForgeHttpError;

/// A final answer: any 2xx or 4xx, a read's last 5xx, or a cached body for a `304`.
pub struct ForgeResponse {
    pub(super) status: u16,
    pub(super) headers: HeaderMap,
    pub(super) body: Vec<u8>,
    pub(super) from_cache: bool,
    pub(super) attempts: u8,
}

impl ForgeResponse {
    pub fn status(&self) -> u16 {
        self.status
    }
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }
    pub fn body(&self) -> &[u8] {
        &self.body
    }
    pub fn into_body(self) -> Vec<u8> {
        self.body
    }
    /// True when a `304 Not Modified` answer was served from the ETag cache.
    pub fn from_cache(&self) -> bool {
        self.from_cache
    }
    /// How many attempts this answer took (1 unless a read retried).
    pub fn attempts(&self) -> u8 {
        self.attempts
    }
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, ForgeHttpError> {
        serde_json::from_slice(&self.body).map_err(|_| ForgeHttpError::Decode)
    }

    /// Map a non-2xx answer to its error. Callers that need a 4xx body read it before this.
    pub fn error_for_status(self) -> Result<Self, ForgeHttpError> {
        self.error_for_status_at(now_ms())
    }

    pub(crate) fn error_for_status_at(self, now_ms: u64) -> Result<Self, ForgeHttpError> {
        let rate_limited = || ForgeHttpError::RateLimited {
            retry_at: retry_at(&self.headers, now_ms),
        };
        match self.status {
            200..=299 => Ok(self),
            401 => Err(ForgeHttpError::Unauthorized),
            403 if exhausted(&self.headers) => Err(rate_limited()),
            403 => Err(ForgeHttpError::Forbidden),
            404 => Err(ForgeHttpError::NotFound),
            429 => Err(rate_limited()),
            status => Err(ForgeHttpError::Status { status }),
        }
    }
}

impl std::fmt::Debug for ForgeResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeResponse")
            .field("status", &self.status)
            .field("body_bytes", &self.body.len())
            .field("from_cache", &self.from_cache)
            .field("attempts", &self.attempts)
            .finish_non_exhaustive()
    }
}

/// A 403 is a rate limit when the provider says so: `Retry-After` or an exhausted remaining count.
fn exhausted(headers: &HeaderMap) -> bool {
    headers.contains_key(header::RETRY_AFTER)
        || ["x-ratelimit-remaining", "ratelimit-remaining"]
            .iter()
            .any(|name| headers.get(*name).and_then(|v| v.to_str().ok()) == Some("0"))
}

pub(crate) fn retry_after_value(value: &str, now_ms: u64) -> Option<u64> {
    let value = value.trim();
    let ceiling = now_ms.saturating_add(300_000);
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        let seconds = value.bytes().fold(0u64, |n, byte| {
            n.saturating_mul(10).saturating_add(u64::from(byte - b'0'))
        });
        return Some(
            now_ms
                .saturating_add(seconds.saturating_mul(1000))
                .min(ceiling),
        );
    }
    let at = chrono::DateTime::parse_from_rfc2822(value)
        .ok()?
        .timestamp_millis();
    Some(u64::try_from(at).unwrap_or(0).clamp(now_ms, ceiling))
}

/// When to retry, in epoch milliseconds: `Retry-After` seconds or date, else a reset header.
fn retry_at(headers: &HeaderMap, now_ms: u64) -> Option<u64> {
    let seconds = |name: &str| -> Option<u64> {
        headers.get(name)?.to_str().ok()?.trim().parse::<u64>().ok()
    };
    if let Some(after) = headers
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| retry_after_value(v, now_ms))
    {
        return Some(after);
    }
    ["x-ratelimit-reset", "ratelimit-reset"]
        .iter()
        .find_map(|name| seconds(name))
        .map(|reset| reset.saturating_mul(1000))
        .filter(|at| *at > now_ms)
        .map(|at| at.min(now_ms.saturating_add(300_000)))
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod retry_after_tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn retry_after_date_and_all_delays_are_bounded() {
        let now = 1_000;
        let mut headers = HeaderMap::new();
        for (name, value, expected) in [
            ("retry-after", "Thu, 01 Jan 1970 00:02:01 GMT", 121_000),
            ("retry-after", "Thu, 01 Jan 1970 00:00:00 GMT", now),
            ("retry-after", "99999", now + 300_000),
            (
                "retry-after",
                "Thu, 01 Jan 2099 00:00:00 GMT",
                now + 300_000,
            ),
            ("x-ratelimit-reset", "99999", now + 300_000),
        ] {
            headers.clear();
            headers.insert(name, HeaderValue::from_str(value).unwrap());
            assert_eq!(retry_at(&headers, now), Some(expected), "{name}: {value}");
        }
    }
}
