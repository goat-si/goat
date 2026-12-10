//! Native Bitbucket backend, owned by Forge-to-Rust Track B Step 4 (Azure DevOps + Bitbucket lane).
//!
//! A port of the forge helper's Bitbucket adapter (`apps/forge-helper/src/drivers/bitbucket*.ts`) and the
//! pinned v1 provider under it (`packages/v1/source-control-bitbucket`). Reads go to Bitbucket Cloud's API
//! (`api.bitbucket.org` for a `bitbucket.org` credential; the helper's production settings name no other
//! API), mutations straight to the pull request's API path. Every answer goes through
//! [v1_wire::WireBackend]; parity is proven by recorded helper fixtures in
//! `tests/fixtures/forge-contract/bitbucket/`.

mod api;
mod direct;
mod json;
mod rate;
mod reads;

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use super::super::{NativeContext, NativeForgeBackend, NativeProvider};
use super::v1_wire::{
    self, Admitted, HttpPool, WireCall, WireProvider, capability_metadata, fail_closed_permissions,
    hold_reason, is_write_method, to_detail, to_summary,
};
use crate::forge::ForgeError;
use api::{Api, Bound};

/// Write methods that only read (`pr-writes.ts` `isMutationMethod`).
const READ_ONLY_WRITES: [&str; 11] = [
    "issue.capabilities",
    "issue.candidates",
    "pr.capabilities",
    "pr.routing_identity",
    "pr.merge_hold",
    "pr.reviewer_candidates",
    "pr.label_candidates",
    "pr.base_candidates",
    "pr.assignee_candidates",
    "pr.milestone_candidates",
    "pr.watch_fingerprints",
];

pub(super) fn build(context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    Some(v1_wire::backend(Bitbucket::new(context)))
}

/// The Bitbucket adapter.
pub(super) struct Bitbucket {
    api: Api,
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn printable(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// `/^[^/\s?#]+\/[^/\s?#]+$/` without `.` or `..` parts.
fn repository_ok(repository: &str) -> bool {
    let parts: Vec<&str> = repository.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && *part != "."
                && *part != ".."
                && !part
                    .chars()
                    .any(|c| c.is_whitespace() || c == '?' || c == '#')
        })
}

/// JavaScript's `decodeURIComponent`; `None` where it would throw.
fn decode_component(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = value.get(at + 1..at + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

impl Bitbucket {
    pub(super) fn new(context: &NativeContext) -> Self {
        Self::with_api_base(context, api::DEFAULT_API_BASE_URL)
    }

    /// The adapter against another Bitbucket Cloud API base (the loopback fixtures' stand-in for the
    /// helper's `GOAT_BITBUCKET_API_BASE_URL` and trusted-host settings).
    pub(super) fn with_api_base(context: &NativeContext, base_url: &str) -> Self {
        let mut config = context.http.clone();
        // The helper never retried a Bitbucket read; bodies past the 8 MB read bound are cut there.
        config.read_retries = 0;
        config.max_body_bytes = config.max_body_bytes.max(64 * 1024 * 1024);
        Self {
            api: Api {
                http: HttpPool::new(config),
                base_url: base_url.to_owned(),
                limits: rate::RateLimits::default(),
            },
        }
    }

    /// `bitbucket.ts` `bound`: the credential, bound to the request's host and the API origin.
    fn bound<'a>(
        &self,
        host: &str,
        repository: &str,
        credential: &'a Admitted,
    ) -> Result<Bound<'a>, ForgeError> {
        let origin = url::Url::parse(credential.origin()).map_err(|_| ForgeError::Unavailable)?;
        let authority = match origin.port() {
            Some(port) => format!("{}:{port}", origin.host_str().unwrap_or("")),
            None => origin.host_str().unwrap_or("").to_owned(),
        };
        let serialized = origin.origin().ascii_serialization();
        if credential.provider() != "bitbucket"
            || serialized != credential.origin()
            || !matches!(origin.scheme(), "http" | "https")
            || !authority.eq_ignore_ascii_case(host)
            || !printable(credential.value().expose())
            || !repository_ok(repository)
        {
            return Err(ForgeError::Unavailable);
        }
        let field = credential.secret_kind().ok_or(ForgeError::Unavailable)?;
        // Bitbucket Cloud's API is on a distinct, fixed first-party authority.
        let api_origin = if serialized == "https://bitbucket.org" {
            "https://api.bitbucket.org".to_owned()
        } else {
            serialized
        };
        Ok(Bound {
            credential,
            api_origin,
            field,
        })
    }

    /// Provider links are part of the returned identity: the page must be this pull request's.
    fn check_link(
        credential: &Admitted,
        repository: &str,
        number: i64,
        link: &str,
    ) -> Result<(), ForgeError> {
        let url = url::Url::parse(link).map_err(|_| ForgeError::Transport)?;
        let origin = url::Url::parse(credential.origin()).map_err(|_| ForgeError::Transport)?;
        let path = decode_component(url.path()).ok_or(ForgeError::Transport)?;
        if url.origin() != origin.origin()
            || !url.username().is_empty()
            || url.password().is_some()
            || path.trim_end_matches('/') != format!("/{repository}/pull-requests/{number}")
        {
            return Err(ForgeError::Transport);
        }
        Ok(())
    }

    async fn read(&self, call: &WireCall<'_>) -> Result<Value, ForgeError> {
        let params = call.params;
        let host = params.get("host").and_then(Value::as_str).unwrap_or("");
        let repository = params
            .get("repository")
            .and_then(Value::as_str)
            .unwrap_or("");
        let number = params
            .get("number")
            .and_then(v1_wire::schema::int)
            .unwrap_or(0);
        let bound = self.bound(host, repository, call.credential)?;
        let repo = reads::repo(repository).map_err(|error| error.forge())?;
        let wire_number = u64::try_from(number).map_err(|_| ForgeError::Transport)?;
        match call.method {
            "pr.get" => {
                let pull_request = self
                    .api
                    .pull_request(&bound, &repo, number)
                    .await
                    .map_err(|e| e.forge())?;
                Self::check_link(call.credential, repository, number, &pull_request.url)?;
                to_summary(
                    host,
                    repository,
                    wire_number,
                    &reads::change_request(&pull_request),
                    &now(),
                )
            }
            "pr.detail" => {
                let detail = self
                    .api
                    .detail(&bound, &repo, number)
                    .await
                    .map_err(|e| e.forge())?;
                Self::check_link(call.credential, repository, number, &detail.url)?;
                to_detail(host, repository, wire_number, &detail, &now())
            }
            "pr.timeline" => self.timeline(&bound, &repo, number).await,
            _ => Err(ForgeError::Unavailable),
        }
    }

    async fn timeline(
        &self,
        bound: &Bound<'_>,
        repo: &reads::Repo,
        number: i64,
    ) -> Result<Value, ForgeError> {
        let activity = self
            .api
            .activity(bound, repo, number)
            .await
            .map_err(|e| e.forge())?;
        Ok(json!({
            "comments": activity.comments,
            "commentCount": activity.comments.len(),
            "commentsTruncated": activity.comments_truncated,
            "reviewThreads": activity.review_threads,
            "commits": activity.commits,
        }))
    }

    /// `pr-reads.ts` `diff`: a commit must name exactly one timeline commit by prefix.
    async fn diff(&self, call: &WireCall<'_>) -> Result<Value, ForgeError> {
        let params = call.params;
        if params.get("path").is_some() {
            return Err(ForgeError::Unavailable);
        }
        let host = params.get("host").and_then(Value::as_str).unwrap_or("");
        let repository = params
            .get("repository")
            .and_then(Value::as_str)
            .unwrap_or("");
        let number = params
            .get("number")
            .and_then(v1_wire::schema::int)
            .unwrap_or(0);
        let commit = match params.get("commit") {
            None => None,
            Some(commit) => {
                let wanted = commit.as_str().unwrap_or("").to_lowercase();
                if !(7..=64).contains(&wanted.len())
                    || !wanted
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                {
                    return Err(ForgeError::NotFound);
                }
                let bound = self.bound(host, repository, call.credential)?;
                let repo = reads::repo(repository).map_err(|error| error.forge())?;
                let timeline = self.timeline(&bound, &repo, number).await?;
                let matches: Vec<String> = timeline["commits"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| item["oid"].as_str())
                    .filter(|oid| oid.to_lowercase().starts_with(&wanted))
                    .map(str::to_owned)
                    .collect();
                let [oid] = matches.as_slice() else {
                    return Err(ForgeError::NotFound);
                };
                Some(oid.clone())
            }
        };
        let bound = self.bound(host, repository, call.credential)?;
        let repo = reads::repo(repository).map_err(|error| error.forge())?;
        let (patch, truncated) = self
            .api
            .diff(&bound, &repo, number, commit.as_deref())
            .await
            .map_err(|e| e.forge())?;
        Ok(json!({"patch": patch, "truncated": truncated, "nextCursor": null}))
    }

    async fn write(&self, call: &WireCall<'_>) -> Result<Value, ForgeError> {
        let params = call.params;
        let host = params.get("host").and_then(Value::as_str).unwrap_or("");
        let repository = params
            .get("repository")
            .and_then(Value::as_str)
            .unwrap_or("");
        let number = params
            .get("number")
            .and_then(v1_wire::schema::int)
            .unwrap_or(0);
        let bound = self.bound(host, repository, call.credential)?;
        if !READ_ONLY_WRITES.contains(&call.method) {
            let direct = direct::Direct {
                http: &self.api.http,
                bound: &bound,
                repository,
                number,
            };
            return direct.write(call.method, params).await;
        }
        let repo = reads::repo(repository).map_err(|error| error.forge())?;
        match call.method {
            "pr.capabilities" => {
                let can_write = self
                    .api
                    .repository_permission(&bound, &repo)
                    .await
                    .map_err(|e| e.forge())?;
                let detail = self
                    .api
                    .detail(&bound, &repo, number)
                    .await
                    .map_err(|e| e.forge())?;
                Self::check_link(call.credential, repository, number, &detail.url)?;
                let mut answer = Map::new();
                answer.insert("capabilities".into(), reads::capabilities());
                answer.insert(
                    "viewerPermissions".into(),
                    Value::Object(fail_closed_permissions(reads::viewer_permissions(
                        can_write,
                    ))),
                );
                answer.extend(capability_metadata(&detail, None));
                Ok(Value::Object(answer))
            }
            "pr.merge_hold" => {
                let detail = self
                    .api
                    .detail(&bound, &repo, number)
                    .await
                    .map_err(|e| e.forge())?;
                Self::check_link(call.credential, repository, number, &detail.url)?;
                Ok(json!({"reason": hold_reason(&detail)}))
            }
            "pr.reviewer_candidates" => self
                .api
                .reviewer_candidates(&bound, &repo, number)
                .await
                .map_err(|e| e.forge()),
            _ => Err(ForgeError::Unavailable),
        }
    }
}

#[async_trait]
impl WireProvider for Bitbucket {
    fn kind(&self) -> NativeProvider {
        NativeProvider::Bitbucket
    }

    async fn call(&self, call: WireCall<'_>) -> Result<Value, ForgeError> {
        match call.method {
            "pr.get" | "pr.detail" | "pr.timeline" => self.read(&call).await,
            "pr.diff" => self.diff(&call).await,
            // Bitbucket publishes no pull request head ref to fetch.
            "pr.checkout_info" => Err(ForgeError::CheckoutUnsupported),
            method if is_write_method(method) => self.write(&call).await,
            _ => Err(ForgeError::Unavailable),
        }
    }

    async fn status(&self, _cwd: Option<&str>, credential: &Admitted) -> Result<Value, ForgeError> {
        let mut state = "unknown";
        let mut account: Option<String> = None;
        let host = url::Url::parse(credential.origin())
            .ok()
            .map(|origin| match origin.port() {
                Some(port) => format!("{}:{port}", origin.host_str().unwrap_or("")),
                None => origin.host_str().unwrap_or("").to_owned(),
            });
        if let Some(host) = &host {
            let viewer = match self.bound(host, "status/probe", credential) {
                Err(error) => Err(error),
                Ok(bound) => self.api.viewer(&bound).await.map_err(|error| error.forge()),
            };
            match viewer {
                Ok(viewer) if !v1_wire::js_trim(&viewer).is_empty() => {
                    state = "authenticated";
                    account = Some(viewer);
                }
                Ok(_) => {}
                Err(error @ ForgeError::RateLimited { .. }) => return Err(error),
                Err(ForgeError::Unavailable) => state = "unauthenticated",
                Err(_) => {}
            }
        }
        Ok(json!({
            "kind": "bitbucket", "label": "Bitbucket", "status": "available", "version": null,
            "installHint": "Add a Bitbucket token for this server.", "detail": null,
            "auth": {"status": state, "account": account, "host": host, "detail": null},
        }))
    }
}

#[cfg(test)]
#[path = "bitbucket/tests.rs"]
mod tests;
