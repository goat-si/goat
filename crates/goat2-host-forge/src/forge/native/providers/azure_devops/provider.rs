//! v1 `AzureDevOpsPullRequestProvider` (`packages/v1/source-control-azure-devops/src/server/AzureDevOpsPullRequestProvider.ts`)
//! over [cli::Scope]: summary, detail, activity, the diff slice and file contents, with the provider's
//! caches. The helper kept one provider per credential, so these caches never cross credentials.
//! File reads the helper ran four at a time run here in the same order, one at a time.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Value, json};

use super::super::v1_wire::{ChangeRequest, Check, MergeCapabilities};
use super::cli::{CliError, CliResult, IterationChanges, Scope};
use super::diff::{
    DiffCursor, FileTexts, MAX_DIFF_SLICE_BYTES, MAX_DIFF_SLICE_EDITS, MAX_DIFF_SLICE_FILES,
    MAX_FILE_DIFF_EDITS, file_patch, format_cursor, parse_cursor, unreadable_file_patch,
};
use super::json::{Change, ItemContent, Iteration, Location, PullRequest};

const DIFF_FILE_CONCURRENCY: usize = 4;
pub(super) const LOCATION_CACHE_CAPACITY: usize = 128;
const CHANGES_CACHE_CAPACITY: usize = 32;
const BLOB_BATCH_FILES: usize = 100;

/// Least recently used goes first (v1 `remember` / `recall`).
struct Lru<V> {
    capacity: usize,
    entries: Vec<(String, V)>,
}

impl<V: Clone> Lru<V> {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Vec::new(),
        }
    }
    fn remember(&mut self, key: String, value: V) {
        self.entries.retain(|(held, _)| *held != key);
        if self.entries.len() >= self.capacity && !self.entries.is_empty() {
            self.entries.remove(0);
        }
        self.entries.push((key, value));
    }
    fn recall(&mut self, key: &str) -> Option<V> {
        let index = self.entries.iter().position(|(held, _)| held == key)?;
        let entry = self.entries.remove(index);
        let value = entry.1.clone();
        self.entries.push(entry);
        Some(value)
    }
}

/// The request a provider operation reads.
#[derive(Clone, Debug)]
pub(super) struct Key<'a> {
    pub cwd: &'a str,
    pub host: &'a str,
    pub repository: &'a str,
    pub number: i64,
}

impl Key<'_> {
    fn location_key(&self) -> String {
        json!([
            self.cwd,
            self.host.to_lowercase(),
            self.repository.to_lowercase(),
            self.number
        ])
        .to_string()
    }
}

/// The slice `getDiff` answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DiffSlice {
    pub patch: String,
    pub truncated: bool,
    pub next_cursor: Option<String>,
}

/// One provider: the caches of one credential.
pub(super) struct Provider {
    locations: Mutex<Lru<Location>>,
    iterations: Mutex<Lru<Vec<Iteration>>>,
    changes: Mutex<Lru<IterationChanges>>,
}

const EMPTY_ITEM: ItemContent = ItemContent {
    contents: String::new(),
    is_binary: false,
};

/// v1 `rollupCheckStatuses`.
fn rollup(checks: &[Check]) -> Option<&'static str> {
    let has = |status: &str| checks.iter().any(|check| check.status == status);
    if checks.is_empty() {
        None
    } else if has("failure") || has("cancelled") {
        Some("failing")
    } else if has("pending") || has("action-required") {
        Some("pending")
    } else if has("success") {
        Some("passing")
    } else {
        None
    }
}

/// v1 `toSummary` / `toChangeRequest` fields shared by every read.
fn change_request(pull_request: &PullRequest, list_row: bool) -> ChangeRequest {
    ChangeRequest {
        number: u64::try_from(pull_request.number).unwrap_or(0),
        title: pull_request.title.clone(),
        url: pull_request.url.clone(),
        head_branch: pull_request.head_branch.clone(),
        base_branch: pull_request.base_branch.clone(),
        state: pull_request.state.to_owned(),
        is_draft: Some(pull_request.is_draft),
        updated_at: Some(pull_request.updated_at.clone()),
        author: pull_request.author.clone(),
        mergeability: Some(pull_request.mergeability.to_owned()),
        // Azure omits line counts; v1's change request (list rows and detail) says 0.
        additions: list_row.then_some(0),
        deletions: list_row.then_some(0),
        labels: list_row.then(|| pull_request.labels.clone()),
        ..ChangeRequest::default()
    }
}

/// A list row: v1 `toChangeRequest`.
pub(super) fn list_row(pull_request: &PullRequest) -> ChangeRequest {
    change_request(pull_request, true)
}

impl Provider {
    pub(super) fn new() -> Self {
        Self {
            locations: Mutex::new(Lru::new(LOCATION_CACHE_CAPACITY)),
            iterations: Mutex::new(Lru::new(LOCATION_CACHE_CAPACITY)),
            changes: Mutex::new(Lru::new(CHANGES_CACHE_CAPACITY)),
        }
    }

    async fn read_pull_request(
        &self,
        scope: &mut Scope<'_>,
        key: &Key<'_>,
    ) -> CliResult<PullRequest> {
        let pull_request = scope.get_pull_request(key.number).await?;
        if let Some(location) = &pull_request.location {
            if let Ok(mut locations) = self.locations.lock() {
                locations.remember(key.location_key(), location.clone());
            }
        }
        Ok(pull_request)
    }

    async fn location_of(
        &self,
        scope: &mut Scope<'_>,
        key: &Key<'_>,
    ) -> CliResult<Option<Location>> {
        let held = self
            .locations
            .lock()
            .ok()
            .and_then(|mut locations| locations.recall(&key.location_key()));
        match held {
            Some(location) => Ok(Some(location)),
            None => Ok(self.read_pull_request(scope, key).await?.location),
        }
    }

    /// v1 `diffScope`: a later slice names its iteration, which the list it was cut from holds.
    async fn diff_scope(
        &self,
        scope: &mut Scope<'_>,
        key: &Key<'_>,
        iteration: Option<i64>,
    ) -> CliResult<Option<(Location, Vec<Iteration>)>> {
        let Some(location) = self.location_of(scope, key).await? else {
            return Ok(None);
        };
        let cache_key = key.location_key();
        let held = self
            .iterations
            .lock()
            .ok()
            .and_then(|mut cache| cache.recall(&cache_key));
        if let (Some(wanted), Some(held)) = (iteration, &held) {
            if held.iter().any(|candidate| candidate.id == wanted) {
                return Ok(Some((location, held.clone())));
            }
        }
        let iterations = scope.list_iterations(&location, key.number).await?;
        if let Ok(mut cache) = self.iterations.lock() {
            cache.remember(cache_key, iterations.clone());
        }
        Ok(Some((location, iterations)))
    }

    async fn changes_of(
        &self,
        scope: &mut Scope<'_>,
        key: &Key<'_>,
        location: &Location,
        iteration: i64,
    ) -> CliResult<IterationChanges> {
        let cache_key = json!([
            key.cwd,
            location.project,
            location.repository,
            key.number,
            iteration
        ])
        .to_string();
        if let Some(held) = self
            .changes
            .lock()
            .ok()
            .and_then(|mut cache| cache.recall(&cache_key))
        {
            return Ok(held);
        }
        let listed = scope
            .list_iteration_changes(location, key.number, iteration)
            .await?;
        if let Ok(mut cache) = self.changes.lock() {
            cache.remember(cache_key, listed.clone());
        }
        Ok(listed)
    }

    async fn latest_changes(
        &self,
        scope: &mut Scope<'_>,
        key: &Key<'_>,
        location: &Location,
        iterations: &[Iteration],
    ) -> CliResult<IterationChanges> {
        match iterations.last() {
            None => Ok(IterationChanges {
                changes: Vec::new(),
                truncated: false,
            }),
            Some(latest) => self.changes_of(scope, key, location, latest.id).await,
        }
    }

    /// v1 `readTexts`: Azure fails reads of absent files, so a new or deleted side is empty.
    async fn read_texts(
        scope: &mut Scope<'_>,
        location: &Location,
        iteration: &Iteration,
        kind: &str,
        path: &str,
        old_path: &str,
    ) -> CliResult<FileTexts> {
        let old = if kind == "new" {
            EMPTY_ITEM
        } else {
            scope
                .read_item_content(location, old_path, &iteration.merge_base_commit)
                .await?
        };
        let new = if kind == "deleted" {
            EMPTY_ITEM
        } else {
            scope
                .read_item_content(location, path, &iteration.head_commit)
                .await?
        };
        Ok(FileTexts {
            binary: old.is_binary || new.is_binary,
            old_contents: old.contents,
            new_contents: new.contents,
        })
    }

    pub(super) async fn viewer(&self, scope: &mut Scope<'_>) -> CliResult<String> {
        Ok(scope.viewer().await?.login)
    }

    /// `getChangeRequestSummary`: checks that cannot be read leave the state unreported.
    pub(super) async fn summary(
        &self,
        scope: &mut Scope<'_>,
        key: &Key<'_>,
    ) -> CliResult<ChangeRequest> {
        let pull_request = self.read_pull_request(scope, key).await?;
        let checks = scope
            .list_policy_checks(pull_request.number, pull_request.is_draft)
            .await
            .ok();
        let mut summary = change_request(&pull_request, false);
        summary.checks_state = checks.as_deref().and_then(rollup).map(str::to_owned);
        Ok(summary)
    }

    /// `getChangeRequest`.
    pub(super) async fn detail(
        &self,
        scope: &mut Scope<'_>,
        key: &Key<'_>,
    ) -> CliResult<ChangeRequest> {
        let pull_request = self.read_pull_request(scope, key).await?;
        let location = pull_request.location.clone();
        let iterations = match &location {
            None => Vec::new(),
            Some(location) => scope
                .list_iterations(location, key.number)
                .await
                .unwrap_or_default(),
        };
        // The trial merge's lastMergeSourceCommit can lag behind a new source push.
        let head_sha = iterations
            .last()
            .map(|iteration| iteration.head_commit.clone());
        let changed_files = match &location {
            None => 0,
            Some(location) => self
                .latest_changes(scope, key, location, &iterations)
                .await
                .map_or(0, |listed| listed.changes.len() as u64),
        };
        let checks = scope
            .list_policy_checks(pull_request.number, pull_request.is_draft)
            .await
            .unwrap_or_default();
        let labels = match &location {
            None => pull_request.labels.clone(),
            Some(location) => scope
                .list_labels(location, key.number)
                .await
                .unwrap_or_else(|_| pull_request.labels.clone()),
        };
        let mut detail = change_request(&pull_request, true);
        detail.labels = Some(labels);
        detail.body = pull_request.body.clone();
        detail.head_sha = head_sha;
        detail.changed_files = Some(changed_files);
        detail.reviewers = pull_request.reviewers.clone();
        detail.checks = checks;
        detail.merge_capabilities = MergeCapabilities {
            merge: true,
            squash: true,
            rebase: false,
            fast_forward: None,
        };
        detail.auto_merge_enabled = Some(pull_request.auto_merge_enabled);
        detail.auto_merge_method = pull_request.auto_merge_method.map(str::to_owned);
        Ok(detail)
    }

    /// `getChangeRequestActivity`: thread comments only (Azure states no commits).
    pub(super) async fn activity(&self, scope: &mut Scope<'_>, key: &Key<'_>) -> CliResult<Value> {
        let location = self.location_of(scope, key).await?;
        let (comments, truncated) = match &location {
            None => (Vec::new(), true),
            Some(location) => match scope.list_threads(location, key.number).await {
                Ok(comments) => (comments, false),
                Err(_) => (Vec::new(), true),
            },
        };
        Ok(json!({
            "comments": comments,
            "commentCount": comments.len(),
            "commentsTruncated": truncated,
            "reviewThreads": [],
            "commits": [],
        }))
    }

    /// `getDiff`: whole files diffed in order until a budget closes the slice.
    pub(super) async fn diff(
        &self,
        scope: &mut Scope<'_>,
        key: &Key<'_>,
        cursor: Option<&str>,
    ) -> CliResult<DiffSlice> {
        let empty = DiffSlice {
            patch: String::new(),
            truncated: false,
            next_cursor: None,
        };
        let cursor = parse_cursor(cursor);
        let Some((location, iterations)) = self
            .diff_scope(scope, key, cursor.map(|cursor| cursor.iteration_id))
            .await?
        else {
            return Ok(empty);
        };
        let iteration = match cursor {
            None => iterations.last(),
            Some(cursor) => iterations
                .iter()
                .find(|candidate| candidate.id == cursor.iteration_id),
        };
        let Some(iteration) = iteration.cloned() else {
            return Ok(empty);
        };
        let listed = self.changes_of(scope, key, &location, iteration.id).await?;
        let changes = &listed.changes;
        let mut sections: Vec<String> = Vec::new();
        let mut truncated = listed.truncated;
        let (mut bytes, mut edits) = (0usize, 0usize);
        let mut index = cursor.map_or(0, |cursor| cursor.file_index);
        let mut full = false;
        let mut blobs: HashMap<String, ItemContent> = HashMap::new();
        let mut blobs_until = index;
        while !full && index < changes.len() {
            if index >= blobs_until {
                blobs_until = index + BLOB_BATCH_FILES;
                let ids: Vec<String> = changes[index..blobs_until.min(changes.len())]
                    .iter()
                    .flat_map(blob_ids_of)
                    .collect();
                blobs = match scope.read_blobs(&location, &ids).await {
                    Ok(read) => read,
                    // Per-file reads then answer, or fail, for each file.
                    Err(CliError::NotFound | CliError::Failed(_) | CliError::Read) => {
                        HashMap::new()
                    }
                    Err(other) => return Err(other),
                };
            }
            let width = batch_width(sections.len(), bytes, edits);
            let batch = &changes[index..(index + width).min(blobs_until).min(changes.len())];
            let mut read = Vec::with_capacity(batch.len());
            for change in batch {
                let texts = match from_blobs(&blobs, change) {
                    Some(texts) => Ok(texts),
                    None => {
                        Self::read_texts(
                            scope,
                            &location,
                            &iteration,
                            change.kind,
                            &change.path,
                            &change.old_path,
                        )
                        .await
                    }
                };
                read.push(match texts {
                    Ok(texts) => Some(texts),
                    // Auth, rate-limit and incomplete answers reach the caller.
                    Err(CliError::NotFound | CliError::Failed(_) | CliError::Read) => None,
                    Err(other) => return Err(other),
                });
            }
            for (change, texts) in batch.iter().zip(read) {
                let file = match texts {
                    None => unreadable_file_patch(change),
                    Some(texts) => file_patch(change, &texts),
                };
                bytes += file.section.len();
                edits += file.edits;
                truncated = truncated || file.truncated;
                sections.push(file.section);
                index += 1;
                // A file is added before the budgets are checked, so an oversized one cannot stall the cursor.
                if bytes >= MAX_DIFF_SLICE_BYTES
                    || edits + MAX_FILE_DIFF_EDITS > MAX_DIFF_SLICE_EDITS
                    || sections.len() >= MAX_DIFF_SLICE_FILES
                    || file.abandoned
                {
                    full = true;
                    break;
                }
            }
        }
        Ok(DiffSlice {
            patch: sections.concat(),
            truncated,
            next_cursor: (index < changes.len()).then(|| {
                format_cursor(DiffCursor {
                    iteration_id: iteration.id,
                    file_index: index,
                })
            }),
        })
    }

    /// `getDiffFileContents`: both sides at the latest iteration.
    pub(super) async fn file_contents(
        &self,
        scope: &mut Scope<'_>,
        key: &Key<'_>,
        kind: &str,
        old_path: &str,
        new_path: &str,
    ) -> CliResult<FileTexts> {
        let Some((location, iterations)) = self.diff_scope(scope, key, None).await? else {
            return Ok(FileTexts::default());
        };
        let Some(iteration) = iterations.last() else {
            return Ok(FileTexts::default());
        };
        Self::read_texts(scope, &location, iteration, kind, new_path, old_path).await
    }
}

/// The blobs a file's two sides need, as the change list names them.
fn blob_ids_of(change: &Change) -> Vec<String> {
    let mut ids = Vec::new();
    if change.kind != "new" {
        ids.extend(change.original_object_id.clone());
    }
    if change.kind != "deleted" {
        ids.extend(change.object_id.clone());
    }
    ids
}

fn from_blobs(blobs: &HashMap<String, ItemContent>, change: &Change) -> Option<FileTexts> {
    let side = |id: &Option<String>| {
        id.as_ref()
            .and_then(|id| blobs.get(&id.to_lowercase()))
            .cloned()
    };
    let old = if change.kind == "new" {
        Some(EMPTY_ITEM)
    } else {
        side(&change.original_object_id)
    }?;
    let new = if change.kind == "deleted" {
        Some(EMPTY_ITEM)
    } else {
        side(&change.object_id)
    }?;
    Some(FileTexts {
        binary: old.is_binary || new.is_binary,
        old_contents: old.contents,
        new_contents: new.contents,
    })
}

/// How many files the next batch reads; files read past a full slice are read again later.
fn batch_width(files: usize, bytes: usize, edits: usize) -> usize {
    if files == 0 {
        return DIFF_FILE_CONCURRENCY;
    }
    let admits = |left: isize, spent: usize| -> isize {
        let per_file = (spent as f64 / files as f64).max(1.0);
        (left as f64 / per_file).ceil() as isize
    };
    let width = (DIFF_FILE_CONCURRENCY as isize)
        .min(MAX_DIFF_SLICE_FILES as isize - files as isize)
        .min(admits(
            MAX_DIFF_SLICE_BYTES as isize - bytes as isize,
            bytes,
        ))
        .min(admits(
            MAX_DIFF_SLICE_EDITS as isize - MAX_FILE_DIFF_EDITS as isize - edits as isize,
            edits,
        ));
    width.max(1) as usize
}
