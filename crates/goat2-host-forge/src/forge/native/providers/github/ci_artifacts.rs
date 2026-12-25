//! pr.build_artifacts: the build artifacts of a pull request's workflow runs, and a look into one.
//!
//! Read-only. An archive is downloaded into memory within a size limit, checked by the workspace's
//! ZIP inspector and never written to disk. Its signed download address is not logged or returned.

use super::super::transport::{Ctx, Rest, raw_failure};
use super::super::{api, mapping::Key};
use super::{log, workflows};
use crate::forge::ForgeError;
use goat2_contracts::{
    PullRequestArtifact, PullRequestArtifactEntry, PullRequestArtifactQuery,
    PullRequestArtifactText, PullRequestArtifactView,
};
use goat2_host_assets::files::archive::{
    ARCHIVE_MAX_ENTRIES, ArchiveInspectError, SafeArchiveEntryInfo, inspect_zip_bytes,
    read_zip_entry_text,
};
use serde_json::{Value, json};

const RUNS: usize = 10;
const ARTIFACTS_PER_RUN: usize = 50;
const ARCHIVE_BYTES: usize = 20 * 1024 * 1024;
const ENTRIES: usize = 500;
/// JSON bytes of the listed entry paths.
const ENTRY_PATH_BYTES: usize = 128 * 1024;
const TEXT_BYTES: u64 = 256 * 1024;
const CUT_TAIL: usize = 4 * 1024;

const EXPIRED: &str = "This artifact has expired on GitHub.";
const TOO_LARGE: &str = "This artifact is larger than 20 MiB. Open it on GitHub.";
const NOT_AVAILABLE: &str = "GitHub did not deliver this artifact.";
const REFUSED_HOST: &str = "The artifact is stored at an address GOAT does not read from.";
const UNSAFE: &str = "This archive is damaged or not safe to open.";
const TOO_MUCH_INSIDE: &str =
    "This archive unpacks to more than GOAT looks into here. Open it on GitHub.";
const NO_ENTRY: &str = "The archive has no such file.";
const NOT_TEXT: &str = "This file cannot be shown as text.";

fn safe_id(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .filter(|id| (1..=goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER).contains(id))
}

fn artifact(row: &Value, run_id: u64) -> Option<PullRequestArtifact> {
    let time = |key: &str| {
        row[key]
            .as_str()
            .filter(|at| at.len() <= 64 && !at.chars().any(char::is_control))
            .map(str::to_owned)
    };
    let name: String = (row["name"].as_str()?.chars())
        .filter(|c| !c.is_control())
        .take(256)
        .collect();
    Some(PullRequestArtifact {
        id: safe_id(&row["id"])?,
        run_id,
        name,
        size_bytes: row["size_in_bytes"]
            .as_u64()
            .filter(|n| *n <= goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER)?,
        expired: row["expired"].as_bool()?,
        created_at: time("created_at"),
        expires_at: time("expires_at"),
    })
}

fn answer(
    artifacts: Option<Vec<PullRequestArtifact>>,
    view: Option<PullRequestArtifactView>,
    truncated: bool,
) -> Result<Value, ForgeError> {
    let mut value = json!({"runs": [], "jobs": [], "truncated": truncated});
    if let Some(artifacts) = artifacts {
        value["artifacts"] = serde_json::to_value(artifacts).map_err(|_| ForgeError::Transport)?;
    }
    if let Some(view) = view {
        value["artifact"] = serde_json::to_value(view).map_err(|_| ForgeError::Transport)?;
    }
    Ok(value)
}

pub(super) async fn read(
    cx: &Ctx,
    key: &Key<'_>,
    head: &str,
    query: &PullRequestArtifactQuery,
) -> Result<Value, ForgeError> {
    let actions = format!(
        "{}/actions",
        api::repo_route(key.repository).ok_or(ForgeError::Transport)?
    );
    match query.artifact_id {
        None => list(cx, key, head, &actions).await,
        Some(id) => {
            let view = view(cx, key, head, &actions, id, query.entry.as_deref()).await?;
            answer(None, Some(view), false)
        }
    }
}

async fn list(cx: &Ctx, key: &Key<'_>, head: &str, actions: &str) -> Result<Value, ForgeError> {
    let runs = workflows::get(cx, format!("{actions}/runs?head_sha={head}&per_page=30")).await?;
    let rows = runs["workflow_runs"]
        .as_array()
        .ok_or(ForgeError::Transport)?;
    let total = runs["total_count"].as_u64().ok_or(ForgeError::Transport)?;
    let ids: Vec<u64> = (rows.iter())
        .filter(|run| workflows::matching(run, key, head))
        .filter_map(|run| safe_id(&run["id"]))
        .collect();
    let mut truncated = ids.len() > RUNS || total > rows.len() as u64;
    let mut artifacts = Vec::new();
    for run in ids.into_iter().take(RUNS) {
        let path = format!("{actions}/runs/{run}/artifacts?per_page={ARTIFACTS_PER_RUN}");
        let page = workflows::get(cx, path).await?;
        let rows = page["artifacts"].as_array().ok_or(ForgeError::Transport)?;
        truncated |= page["total_count"]
            .as_u64()
            .is_none_or(|n| n > rows.len() as u64)
            || rows.len() > ARTIFACTS_PER_RUN;
        let known = rows.iter().take(ARTIFACTS_PER_RUN);
        artifacts.extend(known.filter_map(|row| artifact(row, run)));
    }
    answer(Some(artifacts), None, truncated)
}

async fn view(
    cx: &Ctx,
    key: &Key<'_>,
    head: &str,
    actions: &str,
    id: u64,
    entry: Option<&str>,
) -> Result<PullRequestArtifactView, ForgeError> {
    let route = format!("{actions}/artifacts/{id}");
    let row = cx
        .rest(Rest::get("readWorkflowRuns", route.clone()))
        .await
        .map_err(|e| match e {
            super::GhError::NotFound { .. } => ForgeError::NotFound,
            e => raw_failure(&e),
        })?
        .json()
        .ok_or(ForgeError::Transport)?;
    let run = safe_id(&row["workflow_run"]["id"]).ok_or(ForgeError::NotFound)?;
    let artifact = artifact(&row, run)
        .filter(|artifact| artifact.id == id)
        .ok_or(ForgeError::Transport)?;
    // The artifact id alone could be of any run of the repository.
    let run = workflows::get(cx, format!("{actions}/runs/{run}")).await?;
    if !workflows::matching(&run, key, head) || safe_id(&run["id"]) != Some(artifact.run_id) {
        return Err(ForgeError::NotFound);
    }
    let mut view = PullRequestArtifactView {
        artifact,
        entries: Vec::new(),
        entry_count: 0,
        truncated: false,
        text: None,
        detail: None,
    };
    match download(cx, key, &view.artifact, &route).await? {
        Err(detail) => view.detail = Some(detail.to_owned()),
        Ok(archive) => {
            let entry = entry.map(str::to_owned);
            view = tokio::task::spawn_blocking(move || {
                look_into(&archive, entry.as_deref(), &mut view);
                view
            })
            .await
            .map_err(|_| ForgeError::Transport)?;
        }
    }
    Ok(view)
}

/// The archive's bytes, or why they are not read.
async fn download(
    cx: &Ctx,
    key: &Key<'_>,
    artifact: &PullRequestArtifact,
    route: &str,
) -> Result<Result<Vec<u8>, &'static str>, ForgeError> {
    if artifact.expired {
        return Ok(Err(EXPIRED));
    }
    if artifact.size_bytes > ARCHIVE_BYTES as u64 {
        return Ok(Err(TOO_LARGE));
    }
    let (status, location) = cx
        .log_location(&format!("{route}/zip"))
        .await
        .map_err(|e| raw_failure(&e))?;
    match status {
        401 => return Err(ForgeError::Unauthenticated),
        403 => return Err(ForgeError::Forbidden),
        410 => return Ok(Err(EXPIRED)),
        _ => {}
    }
    let Some(location) = location else {
        return Ok(Err(NOT_AVAILABLE));
    };
    if !log::allowed(&location, key.host, &cx.urls.origin) {
        return Ok(Err(REFUSED_HOST));
    }
    Ok(match cx.storage_get(&location, ARCHIVE_BYTES).await {
        Ok((_, _, true)) => Err(TOO_LARGE),
        Ok((status, body, false)) if (200..300).contains(&status) => Ok(body),
        _ => Err(NOT_AVAILABLE),
    })
}

/// Refuses an end record that names too many entries, or that is not in the plain (not ZIP64) form.
/// Checked before the ZIP reader allocates anything for them.
fn check_directory(bytes: &[u8]) -> Result<(), &'static str> {
    const END: &[u8] = b"PK\x05\x06";
    const ZIP64_LOCATOR: &[u8] = b"PK\x06\x07";
    // A little more than the longest comment allows, so the ZIP reader finds no record this misses.
    let from = bytes
        .len()
        .saturating_sub(22 + usize::from(u16::MAX) + 1024);
    let tail = &bytes[from..];
    let ends: Vec<usize> = (0..tail.len().saturating_sub(21))
        .filter(|at| tail[*at..].starts_with(END))
        .collect();
    if ends.is_empty() {
        return Err(UNSAFE);
    }
    for at in ends {
        let number = |from: usize| u16::from_le_bytes([tail[at + from], tail[at + from + 1]]);
        if usize::from(number(10)) > ARCHIVE_MAX_ENTRIES {
            return Err(TOO_MUCH_INSIDE);
        }
        if number(8) != number(10) || (at >= 20 && tail[at - 20..].starts_with(ZIP64_LOCATOR)) {
            return Err(UNSAFE);
        }
    }
    Ok(())
}

/// Why an archive is not shown. The error itself can carry names out of the archive.
fn refusal(error: &ArchiveInspectError) -> &'static str {
    match error {
        ArchiveInspectError::ZipBomb { .. } | ArchiveInspectError::TooManyEntries { .. } => {
            TOO_MUCH_INSIDE
        }
        _ => UNSAFE,
    }
}

/// The text up to its last whole line, or whole word when it is one line. The redaction may not
/// know the first half of a secret. Text without any space loses a tail longer than most secrets.
fn without_cut_end(text: &str) -> &str {
    let end = text
        .rfind('\n')
        .or_else(|| text.rfind(char::is_whitespace))
        .unwrap_or_else(|| text.floor_char_boundary(text.len().saturating_sub(CUT_TAIL)));
    &text[..end]
}

fn look_into(archive: &[u8], entry: Option<&str>, view: &mut PullRequestArtifactView) {
    let listing = check_directory(archive)
        .and_then(|()| inspect_zip_bytes(archive).map_err(|error| refusal(&error)));
    let listing = match listing {
        Ok(listing) => listing,
        Err(detail) => {
            view.detail = Some(detail.to_owned());
            return;
        }
    };
    view.entry_count = u32::try_from(listing.entry_count).unwrap_or(u32::MAX);
    if let Some(entry) = entry {
        match read_zip_entry_text(archive, entry, TEXT_BYTES) {
            Ok(text) => {
                let known = match text.truncated {
                    true => without_cut_end(&text.text),
                    false => &text.text,
                };
                view.text = Some(PullRequestArtifactText {
                    path: text.path,
                    text: goat2_secret_redaction::redact_text(known),
                    truncated: text.truncated,
                });
            }
            Err(error) => {
                let detail = match error {
                    ArchiveInspectError::EntryNotFound { .. }
                    | ArchiveInspectError::UnsafeEntryPath { .. } => NO_ENTRY,
                    ArchiveInspectError::BinaryEntry { .. }
                    | ArchiveInspectError::EntryIsDirectory { .. }
                    | ArchiveInspectError::EncryptedEntry { .. }
                    | ArchiveInspectError::NestedArchiveBlocked { .. } => NOT_TEXT,
                    error => refusal(&error),
                };
                view.detail = Some(detail.to_owned());
            }
        }
        return;
    }
    let mut used = 0usize;
    for SafeArchiveEntryInfo {
        path,
        size_bytes,
        is_directory,
        ..
    } in listing.entries
    {
        used += path.len() * 2;
        if view.entries.len() == ENTRIES || used > ENTRY_PATH_BYTES {
            view.truncated = true;
            break;
        }
        view.entries.push(PullRequestArtifactEntry {
            path,
            size_bytes,
            is_directory,
        });
    }
}

#[cfg(test)]
#[path = "ci_artifacts_tests.rs"]
mod tests;
