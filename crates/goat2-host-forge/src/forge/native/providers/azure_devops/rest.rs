//! Azure REST transport: origin confinement and API-version negotiation.

use std::sync::Mutex;

use serde_json::Value;
use url::Url;

use super::super::super::{ForgeAuth, ForgeHttpError, ForgeMethod, ForgeRequest};
use super::super::v1_wire::{Admitted, HttpPool};
use super::repo_ref::RepoRef;
use crate::forge::ForgeError;

const VERSIONS: [&str; 3] = ["7.1", "6.1", "5.1"];
const JSON_LIMIT: usize = 16 * 1024 * 1024;
const ZIP_LIMIT: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct Version {
    index: usize,
    preview: bool,
}

#[derive(Default)]
pub(super) struct Rest {
    versions: Mutex<Vec<(String, Version)>>,
}

pub(super) struct Request<'a> {
    pub path: &'a str,
    pub connection: bool,
    pub query: &'a [(&'a str, String)],
    pub method: ForgeMethod,
    pub body: Option<Vec<u8>>,
    pub zip: bool,
    pub preview: bool,
    /// A blobs POST is a read, even though the HTTP client will never retry it.
    pub mutation: bool,
}

fn jwt(token: &str) -> bool {
    let mut parts = token.split('.');
    let (Some(a), Some(b), Some(c), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let valid = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    a.starts_with("eyJ") && valid(a) && !b.is_empty() && valid(b) && valid(c)
}

impl Rest {
    fn version(&self, origin: &str, preview: bool) -> Result<String, ForgeError> {
        let versions = self.versions.lock().map_err(|_| ForgeError::Transport)?;
        let held = versions
            .iter()
            .find(|(key, _)| key == origin)
            .map(|(_, v)| v);
        let index = held.map_or(0, |v| v.index);
        Ok(format!(
            "{}{}",
            VERSIONS[index],
            if preview || held.is_some_and(|v| v.preview) {
                "-preview"
            } else {
                ""
            }
        ))
    }

    fn reject(&self, origin: &str, requested: &str, body: &[u8]) -> Result<bool, ForgeError> {
        let kind = serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|v| v.get("typeKey").and_then(Value::as_str).map(str::to_owned));
        let mut versions = self.versions.lock().map_err(|_| ForgeError::Transport)?;
        if versions.len() >= 256 && !versions.iter().any(|(key, _)| key == origin) {
            versions.clear();
        }
        let index = if let Some(index) = versions.iter().position(|(key, _)| key == origin) {
            index
        } else {
            versions.push((origin.to_owned(), Version::default()));
            versions.len() - 1
        };
        let version = &mut versions[index].1;
        if kind.as_deref() == Some("VssInvalidPreviewVersionException")
            && !requested.ends_with("-preview")
        {
            version.preview = true;
            return Ok(true);
        }
        if kind.as_deref() != Some("VssVersionOutOfRangeException") {
            return Ok(false);
        }
        let Some(next) = VERSIONS
            .iter()
            .position(|v| *v == requested.trim_end_matches("-preview"))
            .map(|i| i + 1)
        else {
            return Ok(false);
        };
        if next >= VERSIONS.len() {
            return Ok(false);
        }
        version.index = version.index.max(next);
        Ok(true)
    }

    pub(super) async fn request(
        &self,
        pool: &HttpPool,
        repo: &RepoRef,
        credential: &Admitted,
        input: Request<'_>,
    ) -> Result<Vec<u8>, ForgeError> {
        let origin = credential.origin();
        let base = if input.connection {
            &repo.organization_url
        } else {
            &repo.api_base_url
        };
        let path = if input.connection {
            "/_apis/connectionData"
        } else {
            input.path
        };
        if !path.starts_with("/_apis/")
            || path.contains(['?', '#', '\\'])
            || path.split('/').any(|p| p == "." || p == "..")
        {
            return Err(ForgeError::Transport);
        }
        let base_url = Url::parse(base).map_err(|_| ForgeError::Transport)?;
        let mut url = Url::parse(&format!("{}{path}", base.trim_end_matches('/')))
            .map_err(|_| ForgeError::Transport)?;
        let root = base_url.path().trim_end_matches('/');
        let valid_path = if input.connection {
            url.path() == format!("{root}/_apis/connectionData")
        } else {
            url.path().starts_with(&format!("{root}/_apis/"))
        };
        if url.origin().ascii_serialization() != origin
            || !url.username().is_empty()
            || url.password().is_some()
            || !valid_path
        {
            return Err(ForgeError::Transport);
        }
        let client = pool.client(origin)?;
        for attempt in 0..4 {
            let version = self.version(origin, input.preview)?;
            url.set_query(None);
            {
                let mut query = url.query_pairs_mut();
                for (key, value) in input.query {
                    query.append_pair(key, value);
                }
                query.append_pair("api-version", &version);
            }
            let auth = if jwt(credential.value().expose()) {
                ForgeAuth::bearer(credential.value())
            } else {
                ForgeAuth::basic("", credential.value())
            };
            let mut request = ForgeRequest::new(input.method, url.clone())
                .auth(auth)
                .credential(credential.identity())
                .header(
                    "Accept",
                    if input.zip {
                        "application/zip"
                    } else {
                        "application/json"
                    },
                );
            if let Some(body) = &input.body {
                request = request.body(body.clone(), "application/json");
            }
            let response = match client.send(request).await {
                Ok(response) => response,
                Err(ForgeHttpError::Redirected { .. }) => return Err(ForgeError::Unauthenticated),
                Err(error) => return Err(error.into()),
            };
            match response.status() {
                200 | 201 => {
                    let media = response
                        .header("content-type")
                        .unwrap_or("")
                        .split(';')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    if media == "text/html" {
                        return Err(ForgeError::Unauthenticated);
                    }
                    if media
                        != if input.zip {
                            "application/zip"
                        } else {
                            "application/json"
                        }
                    {
                        return Err(ForgeError::Transport);
                    }
                    if response.body().len() > if input.zip { ZIP_LIMIT } else { JSON_LIMIT } {
                        return Err(ForgeError::PayloadTooLarge);
                    }
                    if !input.zip && std::str::from_utf8(response.body()).is_err() {
                        return Err(ForgeError::Transport);
                    }
                    return Ok(response.into_body());
                }
                400 if !input.mutation
                    && attempt < 3
                    && response.body().len() <= 64 * 1024
                    && self.reject(origin, &version, response.body())? =>
                {
                    continue;
                }
                203 | 300..=399 | 401 => return Err(ForgeError::Unauthenticated),
                403 => return Err(ForgeError::Forbidden),
                404 => return Err(ForgeError::NotFound),
                429 => return Err(rate_limit(response.header("retry-after"))),
                503 if response.header("retry-after").is_some() => {
                    return Err(rate_limit(response.header("retry-after")));
                }
                _ => return Err(ForgeError::Transport),
            }
        }
        Err(ForgeError::Transport)
    }
}

fn rate_limit(header: Option<&str>) -> ForgeError {
    let now = chrono::Utc::now().timestamp_millis();
    let retry_at = header
        .and_then(|s| {
            s.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .map(|seconds| now as f64 + seconds.max(0.0) * 1000.0)
                .or_else(|| {
                    chrono::DateTime::parse_from_rfc2822(s)
                        .ok()
                        .map(|d| d.timestamp_millis() as f64)
                })
        })
        .filter(|at| *at > now as f64 && *at <= 9_007_199_254_740_991.0)
        .map(|at| at as u64);
    ForgeError::RateLimited { retry_at }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authorization_and_negotiation() {
        assert!(jwt("eyJabc.def.ghi"));
        assert!(!jwt("normal-token"));
        let rest = Rest::default();
        assert_eq!(rest.version("https://example.com", false).unwrap(), "7.1");
        assert!(
            rest.reject(
                "https://example.com",
                "7.1",
                br#"{"typeKey":"VssVersionOutOfRangeException"}"#
            )
            .unwrap()
        );
        assert_eq!(rest.version("https://example.com", false).unwrap(), "6.1");
        assert!(
            rest.reject(
                "https://example.com",
                "6.1",
                br#"{"typeKey":"VssInvalidPreviewVersionException"}"#
            )
            .unwrap()
        );
        assert_eq!(
            rest.version("https://example.com", false).unwrap(),
            "6.1-preview"
        );
        assert_eq!(
            rest.version("https://another.example", false).unwrap(),
            "7.1"
        );
    }
}
