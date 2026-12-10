//! Native Azure DevOps backend, owned by Forge-to-Rust Track B Step 4 (Azure DevOps + Bitbucket lane).
//!
//! A port of the forge helper's Azure DevOps adapter (`apps/forge-helper/src/drivers/azure-devops*.ts`) and
//! the pinned v1 provider under it (`packages/v1/source-control-azure-devops`). Every answer goes through
//! [v1_wire::WireBackend], which keeps the helper server's rules and the host's decoders; HTTP goes
//! only through `ForgeHttpClient`. Parity is proven by recorded helper fixtures in
//! `tests/fixtures/forge-contract/azure-devops/`.

mod blobs;
mod cli;
mod diff;
mod jsdiff;
mod json;
mod provider;
mod repo_ref;
mod rest;
mod writes;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use super::super::{NativeContext, NativeForgeBackend, NativeProvider};
use super::v1_wire::{
    self, Admitted, HttpPool, WireCall, WireProvider, capability_metadata,
    exclude_seen_at_boundary, fail_closed_permissions, hold_reason, list_cursor_at,
    parse_diff_file_paths, to_detail, to_summary,
};
use crate::forge::ForgeError;
use cli::{CliError, CliResult, Scope};
use provider::{Key, Provider};
use repo_ref::{RepoRef, check_link};

/// Provider caches (PR locations, iterations, change lists) never cross credentials.
const MAX_CREDENTIAL_INSTANCES: usize = 8;
/// `pr-reads.ts`: the most diff pages a file-contents lookup follows.
const MAX_CONTENT_PAGES: usize = 100;

pub(super) fn build(context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    Some(v1_wire::backend(AzureDevOps::new(context)))
}

/// The Azure DevOps adapter.
pub(super) struct AzureDevOps {
    http: HttpPool,
    rest: rest::Rest,
    instances: Mutex<Vec<(String, Arc<Provider>)>>,
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// The adapter's `execute` failure mapping, through v1's provider failure reasons.
fn settle<T>(result: CliResult<T>, scope: &Scope<'_>) -> Result<T, ForgeError> {
    result.map_err(|error| match error {
        CliError::RateLimited => ForgeError::RateLimited {
            retry_at: scope.retry_at,
        },
        CliError::NotFound => ForgeError::NotFound,
        CliError::Authentication => ForgeError::Unavailable,
        CliError::Failed(Some(rest::RestError::Fenced(error))) => error,
        CliError::Failed(_) | CliError::Read | CliError::Incomplete => ForgeError::Transport,
    })
}

fn text<'a>(params: &'a Value, key: &str) -> Result<&'a str, ForgeError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or(ForgeError::Unavailable)
}

fn number_of(params: &Value) -> Result<i64, ForgeError> {
    params
        .get("number")
        .and_then(v1_wire::schema::int)
        .ok_or(ForgeError::Unavailable)
}

impl AzureDevOps {
    pub(super) fn new(context: &NativeContext) -> Self {
        let mut config = context.http.clone();
        // The helper never retried an Azure read and accepted blob archives up to 64 MB.
        config.read_retries = 0;
        config.max_body_bytes = rest::ZIP_LIMIT;
        Self {
            http: HttpPool::new(config),
            rest: rest::Rest::default(),
            instances: Mutex::new(Vec::new()),
        }
    }

    /// The provider (and its caches) of one admitted credential.
    fn provider_for(&self, credential: &Admitted) -> Arc<Provider> {
        let identity = credential.identity();
        let configured = identity
            .configured()
            .map(|(id, generation)| (id.as_str().to_owned(), generation));
        let key = json!([
            identity.origin(),
            identity.account(),
            identity.source_fingerprint(),
            configured.as_ref().map(|(id, _)| id),
            configured.as_ref().map(|(_, generation)| generation),
        ])
        .to_string();
        let Ok(mut instances) = self.instances.lock() else {
            return Arc::new(Provider::new());
        };
        if let Some(index) = instances.iter().position(|(held, _)| *held == key) {
            let entry = instances.remove(index);
            let provider = entry.1.clone();
            instances.push(entry);
            return provider;
        }
        if instances.len() >= MAX_CREDENTIAL_INSTANCES {
            instances.remove(0);
        }
        let provider = Arc::new(Provider::new());
        instances.push((key, provider.clone()));
        provider
    }

    fn scope<'a>(&'a self, repo: &'a RepoRef, credential: &'a Admitted) -> Scope<'a> {
        Scope::new(&self.http, &self.rest, repo, credential)
    }

    /// The pull request page a provider answer names must be this repository's.
    fn link(repo: &RepoRef, url: &str, number: i64) -> Result<(), ForgeError> {
        if check_link(repo, url, number) {
            Ok(())
        } else {
            Err(ForgeError::Transport)
        }
    }

    async fn summary(&self, call: &WireCall<'_>, repo: &RepoRef) -> Result<Value, ForgeError> {
        let (key, provider) = self.key(call)?;
        let mut scope = self.scope(repo, call.credential);
        let summary = settle(provider.summary(&mut scope, &key).await, &scope)?;
        Self::link(repo, &summary.url, key.number)?;
        let number = u64::try_from(key.number).map_err(|_| ForgeError::Transport)?;
        to_summary(key.host, key.repository, number, &summary, &now())
    }

    async fn detail(
        &self,
        call: &WireCall<'_>,
        repo: &RepoRef,
    ) -> Result<v1_wire::ChangeRequest, ForgeError> {
        let (key, provider) = self.key(call)?;
        let mut scope = self.scope(repo, call.credential);
        let detail = settle(provider.detail(&mut scope, &key).await, &scope)?;
        Self::link(repo, &detail.url, key.number)?;
        Ok(detail)
    }

    fn key<'a>(&self, call: &WireCall<'a>) -> Result<(Key<'a>, Arc<Provider>), ForgeError> {
        let key = Key {
            cwd: call.params.get("cwd").and_then(Value::as_str).unwrap_or(""),
            host: text(call.params, "host")?,
            repository: text(call.params, "repository")?,
            number: number_of(call.params)?,
        };
        Ok((key, self.provider_for(call.credential)))
    }

    async fn list(&self, call: &WireCall<'_>, repo: &RepoRef) -> Result<Value, ForgeError> {
        let params = call.params;
        let involvement = params
            .get("involvement")
            .and_then(Value::as_str)
            .unwrap_or("all");
        if matches!(involvement, "assigned" | "mentions") {
            return Err(ForgeError::Unavailable);
        }
        // Azure has no text search for pull requests.
        if params
            .get("query")
            .and_then(Value::as_str)
            .is_some_and(|query| !v1_wire::js_trim(query).is_empty())
        {
            return Err(ForgeError::Unavailable);
        }
        let host = text(params, "host")?;
        let repository = text(params, "repository")?;
        let provider = self.provider_for(call.credential);
        if involvement != "all" {
            let mut scope = self.scope(repo, call.credential);
            settle(provider.viewer(&mut scope).await, &scope)?;
        }
        let cursor = params.get("cursor").filter(|cursor| cursor.is_object());
        let delivered = cursor
            .and_then(|cursor| cursor.get("delivered"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let state = params.get("state").and_then(Value::as_str).unwrap_or("all");
        let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(0);
        let mut scope = self.scope(repo, call.credential);
        let page = settle(
            scope
                .list_pull_requests(state, involvement, limit, delivered)
                .await,
            &scope,
        )?;
        let synced_at = now();
        let mut fetched = Vec::with_capacity(page.items.len());
        for row in &page.items {
            Self::link(repo, &row.url, row.number)?;
            let number = u64::try_from(row.number).map_err(|_| ForgeError::Transport)?;
            fetched.push(to_summary(
                host,
                repository,
                number,
                &provider::list_row(row),
                &synced_at,
            )?);
        }
        let items = exclude_seen_at_boundary(cursor, fetched.clone());
        let mut result = json!({
            "scopeId": params.get("scopeId"), "host": host, "repository": repository,
            "items": items, "truncated": page.truncated, "continues": true,
        });
        if page.truncated
            && !fetched.is_empty()
            && let Some(object) = result.as_object_mut()
        {
            object.insert(
                "nextCursor".into(),
                list_cursor_at(params, &fetched, page.cursor_advance, None)?,
            );
        }
        Ok(result)
    }

    async fn timeline(&self, call: &WireCall<'_>, repo: &RepoRef) -> Result<Value, ForgeError> {
        let (key, provider) = self.key(call)?;
        let mut scope = self.scope(repo, call.credential);
        settle(provider.activity(&mut scope, &key).await, &scope)
    }

    /// `pr-reads.ts` `scopedCommit`: a commit must name exactly one of the timeline's commits, and
    /// Azure's timeline names none.
    async fn scoped_commit(&self, call: &WireCall<'_>, repo: &RepoRef) -> Result<(), ForgeError> {
        let Some(commit) = call.params.get("commit") else {
            return Ok(());
        };
        let wanted = commit.as_str().unwrap_or("").to_lowercase();
        if !(7..=64).contains(&wanted.len())
            || !wanted
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(ForgeError::NotFound);
        }
        // The timeline is read first, as the helper does; Azure's names no commits, so nothing matches.
        let timeline = self.timeline(call, repo).await?;
        let matches = timeline["commits"].as_array().map_or(0, |commits| {
            commits
                .iter()
                .filter(|item| {
                    item["oid"]
                        .as_str()
                        .is_some_and(|oid| oid.to_lowercase().starts_with(&wanted))
                })
                .count()
        });
        debug_assert_eq!(matches, 0);
        Err(ForgeError::NotFound)
    }

    async fn diff_page(
        &self,
        call: &WireCall<'_>,
        repo: &RepoRef,
        cursor: Option<&str>,
    ) -> Result<Value, ForgeError> {
        let (key, provider) = self.key(call)?;
        let mut scope = self.scope(repo, call.credential);
        let slice = settle(provider.diff(&mut scope, &key, cursor).await, &scope)?;
        Ok(
            json!({"patch": slice.patch, "truncated": slice.truncated, "nextCursor": slice.next_cursor}),
        )
    }

    async fn diff(&self, call: &WireCall<'_>, repo: &RepoRef) -> Result<Value, ForgeError> {
        // Azure cannot read one withheld file's diff on its own.
        if call.params.get("path").is_some() {
            return Err(ForgeError::Unavailable);
        }
        self.scoped_commit(call, repo).await?;
        let cursor = call.params.get("cursor").and_then(Value::as_str);
        self.diff_page(call, repo, cursor).await
    }

    async fn contents(&self, call: &WireCall<'_>, repo: &RepoRef) -> Result<Value, ForgeError> {
        self.scoped_commit(call, repo).await?;
        let old_path = text(call.params, "oldPath")?;
        let new_path = text(call.params, "newPath")?;
        let kind = text(call.params, "changeType")?;
        let mut cursor: Option<String> = None;
        let mut seen: Vec<String> = Vec::new();
        loop {
            if let Some(cursor) = &cursor {
                if seen.contains(cursor) || seen.len() >= MAX_CONTENT_PAGES {
                    return Err(ForgeError::PayloadTooLarge);
                }
                seen.push(cursor.clone());
            }
            let page = self.diff_page(call, repo, cursor.as_deref()).await?;
            let named = parse_diff_file_paths(page["patch"].as_str().unwrap_or(""))
                .into_iter()
                .any(|file| {
                    let old = file
                        .old_path
                        .clone()
                        .or_else(|| file.new_path.clone())
                        .unwrap_or_default();
                    let new = file.new_path.or(file.old_path).unwrap_or_default();
                    old == old_path && new == new_path
                });
            if named {
                let (key, provider) = self.key(call)?;
                let mut scope = self.scope(repo, call.credential);
                let texts = settle(
                    provider
                        .file_contents(&mut scope, &key, kind, old_path, new_path)
                        .await,
                    &scope,
                )?;
                return Ok(
                    json!({"oldContents": texts.old_contents, "newContents": texts.new_contents}),
                );
            }
            match page["nextCursor"].as_str() {
                Some(next) => cursor = Some(next.to_owned()),
                None => return Err(ForgeError::NotFound),
            }
        }
    }

    async fn write(&self, call: &WireCall<'_>, repo: &RepoRef) -> Result<Value, ForgeError> {
        let number = number_of(call.params)?;
        let target = writes::Target {
            http: &self.http,
            rest: &self.rest,
            repo,
            credential: call.credential,
        };
        if let Some(answer) =
            writes::direct_write(&target, call.method, number, call.params).await?
        {
            return Ok(answer);
        }
        let detail = self.detail(call, repo).await?;
        if call.method == "pr.merge_hold" {
            return Ok(json!({"reason": hold_reason(&detail)}));
        }
        let viewer = target.viewer().await?;
        let mut answer = Map::new();
        answer.insert("capabilities".into(), writes::write_capabilities());
        answer.insert(
            "viewerPermissions".into(),
            Value::Object(fail_closed_permissions(writes::viewer_permissions())),
        );
        answer.extend(capability_metadata(&detail, Some(&viewer.id)));
        Ok(Value::Object(answer))
    }
}

#[async_trait]
impl WireProvider for AzureDevOps {
    fn kind(&self) -> NativeProvider {
        NativeProvider::AzureDevops
    }

    async fn call(&self, call: WireCall<'_>) -> Result<Value, ForgeError> {
        let served = matches!(
            call.method,
            "pr.get"
                | "pr.detail"
                | "pr.list"
                | "pr.timeline"
                | "pr.diff"
                | "pr.diff_file_contents"
        ) || v1_wire::is_write_method(call.method);
        if !served {
            return Err(ForgeError::Unavailable);
        }
        let repo = repo_ref::admitted(call.params, call.credential)?;
        match call.method {
            "pr.get" => self.summary(&call, &repo).await,
            "pr.detail" => {
                let detail = self.detail(&call, &repo).await?;
                let (key, _) = self.key(&call)?;
                let number = u64::try_from(key.number).map_err(|_| ForgeError::Transport)?;
                to_detail(key.host, key.repository, number, &detail, &now())
            }
            "pr.list" => self.list(&call, &repo).await,
            "pr.timeline" => self.timeline(&call, &repo).await,
            "pr.diff" => self.diff(&call, &repo).await,
            "pr.diff_file_contents" => self.contents(&call, &repo).await,
            _ => self.write(&call, &repo).await,
        }
    }

    async fn status(&self, _cwd: Option<&str>, credential: &Admitted) -> Result<Value, ForgeError> {
        // The identity read needs an organization, which a host-wide probe does not name.
        let host = (credential.provider() == "azure-devops")
            .then(|| url::Url::parse(credential.origin()).ok())
            .flatten()
            .and_then(|url| {
                let host = url.host_str()?;
                Some(match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_owned(),
                })
            });
        Ok(json!({
            "kind": "azure-devops", "label": "Azure DevOps", "status": "available",
            "version": null,
            "installHint": "Run `az login`, set AZURE_DEVOPS_EXT_PAT, or add an Azure DevOps token for this server.",
            "detail": null,
            "auth": {
                "status": if host.is_some() { "unknown" } else { "unauthenticated" },
                "account": if host.is_some() { credential.account() } else { None },
                "host": host, "detail": null,
            }
        }))
    }
}

#[cfg(test)]
#[path = "azure_devops/tests.rs"]
mod tests;
