//! The Azure DevOps REST transport (`apps/forge-helper/src/drivers/azure-devops-rest.ts`): a PAT as Basic
//! auth with an empty user (an Entra ID JWT as Bearer), API-version negotiation per origin
//! (7.1 → 6.1 → 5.1, then `-preview`), URLs bound to the snapshot origin and to the project or
//! `connectionData` route, Azure's sign-in answers read as unauthenticated, and bounded bodies.
//! Redirects are never followed and nothing is retried except a read whose API version was refused.

use std::sync::Mutex;

use serde_json::Value;
use url::Url;

use super::super::super::{ForgeAuth, ForgeHttpError, ForgeMethod, ForgeRequest};
use super::super::v1_wire::{Admitted, HttpPool};
use super::repo_ref::RepoRef;

const VERSIONS: [&str; 3] = ["7.1", "6.1", "5.1"];
const MAX_ATTEMPTS: usize = VERSIONS.len() + 1;
const MAX_NEGOTIATED_ORIGINS: usize = 256;
pub(super) const JSON_LIMIT: usize = 16 * 1024 * 1024;
pub(super) const ZIP_LIMIT: usize = 64 * 1024 * 1024;
const ERROR_BODY_LIMIT: usize = 64 * 1024;

/// `AzureRestFailure`: value-free.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RestError {
    Unauthenticated,
    Forbidden,
    NotFound,
    RateLimited(Option<u64>),
    TooLarge,
    Transport,
    /// The dispatch fence refused the request before it left ([Admitted::before_send]).
    Fenced(crate::forge::ForgeError),
}

/// Where a request goes: below the project API base, or exactly `<organization>/_apis/connectionData`.
#[derive(Clone, Copy, Debug)]
pub(super) enum Route<'a> {
    Project(&'a str),
    ConnectionData,
}

pub(super) struct Call<'a> {
    pub route: Route<'a>,
    pub query: Vec<(&'static str, String)>,
    pub method: ForgeMethod,
    pub body: Option<Vec<u8>>,
    pub zip: bool,
    pub preview: bool,
    /// A write: a refused API version is not retried (nothing is ever sent twice).
    pub mutation: bool,
}

impl<'a> Call<'a> {
    pub(super) fn get(route: Route<'a>) -> Self {
        Self {
            route,
            query: Vec::new(),
            method: ForgeMethod::Get,
            body: None,
            zip: false,
            preview: false,
            mutation: false,
        }
    }
    pub(super) fn query(mut self, query: Vec<(&'static str, String)>) -> Self {
        self.query = query;
        self
    }
    pub(super) fn preview(mut self) -> Self {
        self.preview = true;
        self
    }
}

/// `azureAuthorization`: an Entra ID access token (a JWT) is a bearer token, anything else a PAT.
fn is_jwt(token: &str) -> bool {
    let parts: Vec<&str> = token.split('.').collect();
    let word = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    parts.len() == 3
        && parts[0].starts_with("eyJ")
        && word(parts[0])
        && !parts[1].is_empty()
        && word(parts[1])
        && word(parts[2])
}

#[derive(Default)]
struct Negotiated {
    index: Vec<(String, usize)>,
    preview: Vec<String>,
}

/// API versions each origin has negotiated (the helper keeps these per process).
#[derive(Default)]
pub(super) struct Rest {
    negotiated: Mutex<Negotiated>,
}

fn media_type(value: Option<&str>) -> String {
    value
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

/// `retryAt`: `Retry-After` seconds or an HTTP date, in epoch milliseconds, if in the future.
pub(super) fn retry_at(header: Option<&str>) -> Option<u64> {
    let header = header.filter(|h| !h.is_empty())?;
    let now = chrono::Utc::now().timestamp_millis() as f64;
    let at = match header.trim().parse::<f64>() {
        Ok(seconds) if seconds.is_finite() => now + seconds.max(0.0) * 1000.0,
        _ => chrono::DateTime::parse_from_rfc2822(header)
            .ok()?
            .timestamp_millis() as f64,
    };
    let at = at.trunc();
    (at > now && at <= 9_007_199_254_740_991.0).then_some(at as u64)
}

impl Rest {
    fn version(&self, origin: &str, preview: bool) -> Result<String, RestError> {
        let negotiated = self.negotiated.lock().map_err(|_| RestError::Transport)?;
        let index = negotiated
            .index
            .iter()
            .find(|(held, _)| held == origin)
            .map_or(0, |(_, index)| *index);
        let version = VERSIONS.get(index).copied().unwrap_or("7.1");
        Ok(
            if preview || negotiated.preview.iter().any(|held| held == origin) {
                format!("{version}-preview")
            } else {
                version.to_owned()
            },
        )
    }

    /// `recordApiVersionRejection`: true when the refused read should go again.
    fn rejected(&self, origin: &str, requested: &str, body: &[u8]) -> Result<bool, RestError> {
        let type_key = serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|value| value.get("typeKey").cloned());
        let type_key = type_key.as_ref().and_then(Value::as_str);
        let mut negotiated = self.negotiated.lock().map_err(|_| RestError::Transport)?;
        if negotiated.index.len() >= MAX_NEGOTIATED_ORIGINS
            && !negotiated.index.iter().any(|(held, _)| held == origin)
        {
            negotiated.index.clear();
        }
        if negotiated.preview.len() >= MAX_NEGOTIATED_ORIGINS
            && !negotiated.preview.iter().any(|held| held == origin)
        {
            negotiated.preview.clear();
        }
        if type_key == Some("VssInvalidPreviewVersionException") && !requested.ends_with("-preview")
        {
            if !negotiated.preview.iter().any(|held| held == origin) {
                negotiated.preview.push(origin.to_owned());
            }
            return Ok(true);
        }
        if type_key != Some("VssVersionOutOfRangeException") {
            return Ok(false);
        }
        let base = requested.strip_suffix("-preview").unwrap_or(requested);
        let Some(next) = VERSIONS.iter().position(|v| *v == base).map(|i| i + 1) else {
            return Ok(false);
        };
        if next >= VERSIONS.len() {
            return Ok(false);
        }
        // Never move back up: a concurrent request may already have negotiated lower.
        match negotiated.index.iter_mut().find(|(held, _)| held == origin) {
            Some((_, index)) => *index = (*index).max(next),
            None => negotiated.index.push((origin.to_owned(), next)),
        }
        Ok(true)
    }

    /// `routeUrl` without the query.
    fn route_url(&self, repo: &RepoRef, origin: &str, route: Route<'_>) -> Result<Url, RestError> {
        let (base, path) = match route {
            Route::ConnectionData => (repo.organization_url.as_str(), "/_apis/connectionData"),
            Route::Project(path) => (repo.api_base_url.as_str(), path),
        };
        if !path.starts_with("/_apis/")
            || path.contains(['?', '#', '\\'])
            || path.split('/').any(|part| part == "." || part == "..")
        {
            return Err(RestError::Transport);
        }
        let url = Url::parse(&format!("{}{path}", base.trim_end_matches('/')))
            .map_err(|_| RestError::Transport)?;
        let base_path = Url::parse(base)
            .map_err(|_| RestError::Transport)?
            .path()
            .trim_end_matches('/')
            .to_owned();
        let bound = match route {
            Route::ConnectionData => url.path() == format!("{base_path}/_apis/connectionData"),
            Route::Project(_) => url.path().starts_with(&format!("{base_path}/_apis/")),
        };
        if url.origin().ascii_serialization() != origin
            || !url.username().is_empty()
            || url.password().is_some()
            || !bound
        {
            return Err(RestError::Transport);
        }
        Ok(url)
    }

    /// `azureRequest`: JSON routes answer UTF-8 text, the zip route bytes.
    pub(super) async fn request(
        &self,
        pool: &HttpPool,
        repo: &RepoRef,
        credential: &Admitted,
        call: Call<'_>,
    ) -> Result<Vec<u8>, RestError> {
        let token = credential.value();
        if token.expose().is_empty() || !token.expose().bytes().all(|b| (0x21..=0x7e).contains(&b))
        {
            return Err(RestError::Unauthenticated);
        }
        let origin = credential.origin();
        let client = pool.client(origin).map_err(|_| RestError::Transport)?;
        let accept = if call.zip {
            "application/zip"
        } else {
            "application/json"
        };
        for attempt in 1..=MAX_ATTEMPTS {
            let mut url = self.route_url(repo, origin, call.route)?;
            let version = self.version(origin, call.preview)?;
            {
                let mut query = url.query_pairs_mut();
                for (key, value) in &call.query {
                    query.append_pair(key, value);
                }
                query.append_pair("api-version", &version);
            }
            let auth = if is_jwt(token.expose()) {
                ForgeAuth::bearer(token)
            } else {
                ForgeAuth::basic("", token)
            };
            let mut request = ForgeRequest::new(call.method, url)
                .auth(auth)
                .credential(credential.identity())
                .header("accept", accept);
            if let Some(body) = &call.body {
                request = request.body(body.clone(), "application/json");
            }
            credential
                .before_send(call.method)
                .map_err(RestError::Fenced)?;
            let response = match client.send(request).await {
                Ok(response) => response,
                Err(ForgeHttpError::Fenced(error)) => {
                    credential.not_sent(call.method);
                    return Err(RestError::Fenced(error));
                }
                // 3xx is Azure sending an unusable token to its sign-in page.
                Err(ForgeHttpError::Redirected { .. }) => return Err(RestError::Unauthenticated),
                Err(ForgeHttpError::BodyTooLarge) => return Err(RestError::TooLarge),
                Err(_) => return Err(RestError::Transport),
            };
            let status = response.status();
            if status == 200 || status == 201 {
                let media = media_type(response.header("content-type"));
                if media != accept {
                    // Azure's sign-in page answers 200 text/html to a token it does not accept.
                    return Err(if media == "text/html" {
                        RestError::Unauthenticated
                    } else {
                        RestError::Transport
                    });
                }
                if response.body().len() > if call.zip { ZIP_LIMIT } else { JSON_LIMIT } {
                    return Err(RestError::TooLarge);
                }
                if !call.zip && std::str::from_utf8(response.body()).is_err() {
                    return Err(RestError::Transport);
                }
                return Ok(response.into_body());
            }
            if status == 400 {
                let body = if response.body().len() <= ERROR_BODY_LIMIT {
                    response.body()
                } else {
                    &[]
                };
                if !call.mutation
                    && attempt < MAX_ATTEMPTS
                    && self.rejected(origin, &version, body)?
                {
                    continue;
                }
                return Err(RestError::Transport);
            }
            return Err(match status {
                203 | 300..=399 | 401 => RestError::Unauthenticated,
                403 => RestError::Forbidden,
                404 => RestError::NotFound,
                429 => RestError::RateLimited(retry_at(response.header("retry-after"))),
                503 if response.header("retry-after").is_some() => {
                    RestError::RateLimited(retry_at(response.header("retry-after")))
                }
                _ => RestError::Transport,
            });
        }
        Err(RestError::Transport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_pick_their_scheme() {
        assert!(is_jwt("eyJhbGciOi.eyJzdWIi.c2ln"));
        assert!(is_jwt("eyJa.b."));
        assert!(!is_jwt("plain-personal-access-token"));
        assert!(!is_jwt("eyJa..c"));
    }

    #[test]
    fn negotiation_only_moves_down_and_is_per_origin() {
        let rest = Rest::default();
        let origin = "https://dev.azure.com";
        assert_eq!(rest.version(origin, false).unwrap(), "7.1");
        assert_eq!(rest.version(origin, true).unwrap(), "7.1-preview");
        let out_of_range = br#"{"typeKey":"VssVersionOutOfRangeException"}"#;
        assert!(rest.rejected(origin, "7.1", out_of_range).unwrap());
        assert_eq!(rest.version(origin, false).unwrap(), "6.1");
        // A late answer for 7.1 cannot move the origin back up.
        assert!(rest.rejected(origin, "7.1", out_of_range).unwrap());
        assert_eq!(rest.version(origin, false).unwrap(), "6.1");
        assert!(rest.rejected(origin, "6.1", out_of_range).unwrap());
        assert!(!rest.rejected(origin, "5.1", out_of_range).unwrap());
        let preview = br#"{"typeKey":"VssInvalidPreviewVersionException"}"#;
        assert!(rest.rejected(origin, "5.1", preview).unwrap());
        assert!(!rest.rejected(origin, "5.1-preview", preview).unwrap());
        assert_eq!(rest.version(origin, false).unwrap(), "5.1-preview");
        assert_eq!(rest.version("https://other.example", false).unwrap(), "7.1");
        assert!(!rest.rejected(origin, "7.1", b"not json").unwrap());
    }

    #[test]
    fn retry_after_is_seconds_or_a_date_in_the_future() {
        let now = chrono::Utc::now().timestamp_millis() as u64;
        let at = retry_at(Some("30")).unwrap();
        assert!(at >= now + 29_000 && at <= now + 31_000);
        assert_eq!(retry_at(Some("0")), None);
        assert_eq!(retry_at(Some("")), None);
        assert_eq!(retry_at(Some("Wed, 21 Oct 2015 07:28:00 GMT")), None);
        assert!(retry_at(Some("Wed, 21 Oct 2099 07:28:00 GMT")).is_some());
    }
}
