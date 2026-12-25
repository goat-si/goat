//! pr.diff_batch: the changed files of a pull request with their sizes, and the patches of several
//! of them at once.
//!
//! A page is one read of the files API, so a pull request too large for GitHub's own diff still
//! lists. Small patches come along. Large ones are left out and read later from the same page,
//! which the patches cursor names together with the two commits it was read at.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

use super::super::transport::{Ctx, Rest, reason_failure};
use super::{frame, page, request_route};
use crate::forge::ForgeError;

const CURSOR: &str = "goat2-files-v1:";
const ROWS: usize = 100;
/// GitHub lists at most 3,000 files.
const LAST_PAGE: u32 = 30;
/// JSON bytes of one patch, and of all patches of a page, that come along with the list.
const INLINE_FILE: usize = 48 * 1024;
const INLINE_PAGE: usize = 256 * 1024;
const PAGE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Position {
    page: u32,
    base: String,
    head: String,
}

impl Position {
    fn encode(&self) -> Result<String, ForgeError> {
        let bytes = serde_json::to_vec(self).map_err(|_| ForgeError::Transport)?;
        Ok(format!("{CURSOR}{}", URL_SAFE_NO_PAD.encode(bytes)))
    }

    fn decode(cursor: &str) -> Option<Self> {
        let bytes = URL_SAFE_NO_PAD.decode(cursor.strip_prefix(CURSOR)?).ok()?;
        serde_json::from_slice::<Self>(&bytes).ok().filter(|at| {
            (1..=LAST_PAGE).contains(&at.page)
                && commit_id(&at.base).as_deref() == Some(at.base.as_str())
                && commit_id(&at.head).as_deref() == Some(at.head.as_str())
        })
    }
}

fn commit_id(value: &str) -> Option<String> {
    (matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

/// The commits the pull request compares now: base, head.
async fn commits(cx: &Ctx, route: &str) -> Result<(String, String), ForgeError> {
    let reply = cx
        .rest(Rest::get("getPullRequestDiff", route))
        .await
        .map_err(|e| reason_failure(&e))?;
    let pull = reply.json().ok_or(ForgeError::Transport)?;
    let id = |side: &str| pull[side]["sha"].as_str().and_then(commit_id);
    id("base").zip(id("head")).ok_or(ForgeError::Transport)
}

async fn rows(cx: &Ctx, route: &str, page: u32) -> Result<Vec<Value>, ForgeError> {
    let path = format!("{route}/files?per_page={ROWS}&page={page}");
    let reply = cx
        .rest(
            Rest::get("getPullRequestDiff", path)
                .max_bytes(PAGE_BYTES)
                .timeout(Duration::from_secs(60)),
        )
        .await
        .map_err(|e| reason_failure(&e))?;
    match reply.json() {
        Some(Value::Array(rows)) => Ok(rows),
        _ => Err(ForgeError::Transport),
    }
}

/// One file of a page: its list entry and its patch section.
struct File {
    entry: Value,
    patch: String,
    /// GitHub sent the patch, or there is none to send.
    readable: bool,
}

fn file(row: &Value) -> Option<File> {
    let rendered = page::files_page(std::slice::from_ref(row), 1);
    let patch = rendered["patch"]
        .as_str()
        .filter(|patch| !patch.is_empty())?;
    let count = |key: &str| u32::try_from(row[key].as_u64().unwrap_or(0)).unwrap_or(u32::MAX);
    let (additions, deletions) = (count("additions"), count("deletions"));
    let previous = row["previous_filename"].as_str().filter(|p| !p.is_empty());
    let status = row["status"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let change = match status.as_str() {
        "added" | "copied" => "new",
        "removed" => "deleted",
        "renamed" if additions == 0 && deletions == 0 => "rename-pure",
        "renamed" => "rename-changed",
        _ => "change",
    };
    let mut entry = json!({
        "path": row["filename"], "changeType": change,
        "additions": additions, "deletions": deletions, "patchDeferred": false,
    });
    if status == "renamed"
        && let Some(previous) = previous
    {
        entry["previousPath"] = json!(previous);
    }
    Some(File {
        entry,
        patch: patch.to_owned(),
        readable: rendered.get("omittedFileStats").is_none(),
    })
}

fn json_len(text: &str) -> usize {
    serde_json::to_string(text).map_or(usize::MAX, |json| json.len())
}

pub(crate) async fn rpc_diff_batch(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let route = request_route(params)?;
    let known = ["cwd", "host", "repository", "number", "cursor", "paths"];
    let object = params.as_object().ok_or(ForgeError::Transport)?;
    if object.keys().any(|key| !known.contains(&key.as_str())) {
        return Err(ForgeError::Transport);
    }
    let at = match object.get("cursor") {
        None => None,
        Some(cursor) => {
            Some((cursor.as_str().and_then(Position::decode)).ok_or(ForgeError::BadRequest)?)
        }
    };
    let paths = match object.get("paths") {
        None => None,
        Some(paths) => Some(
            serde_json::from_value::<Vec<String>>(paths.clone())
                .map_err(|_| ForgeError::BadRequest)?,
        ),
    };
    let (base, head) = commits(cx, &route).await?;
    let at = match at {
        Some(at) if (&at.base, &at.head) != (&base, &head) => return Err(ForgeError::Invalidated),
        Some(at) => at,
        None if paths.is_some() => return Err(ForgeError::BadRequest),
        None => Position {
            page: 1,
            base,
            head,
        },
    };
    let rows = rows(cx, &route, at.page).await?;
    // The list has no commit of its own: it is the one of the cursor only if nothing moved while
    // it was read.
    if commits(cx, &route).await? != (at.base.clone(), at.head.clone()) {
        return Err(ForgeError::Invalidated);
    }
    let files: Vec<File> = rows.iter().filter_map(file).collect();
    match paths {
        None => list(files, rows.len(), &at),
        Some(paths) => patches(files, &paths, &at),
    }
}

fn list(files: Vec<File>, rows: usize, at: &Position) -> Result<Value, ForgeError> {
    let mut patch = String::new();
    let mut inline = 0usize;
    let mut deferred = false;
    let mut entries = Vec::with_capacity(files.len());
    for mut file in files {
        let size = json_len(&file.patch);
        if file.readable && size <= INLINE_FILE && inline + size <= INLINE_PAGE {
            inline += size;
            patch.push_str(&file.patch);
        } else {
            file.entry["patchDeferred"] = json!(true);
            deferred = true;
        }
        entries.push(file.entry);
    }
    let full = rows >= ROWS;
    // A row without a usable name has no entry, and the answer must not look complete then.
    let unnamed = entries.len() < rows;
    let next = (full && at.page < LAST_PAGE)
        .then(|| {
            let page = at.page + 1;
            Position { page, ..at.clone() }.encode()
        })
        .transpose()?;
    let mut value = json!({
        "patch": patch, "truncated": unnamed || (full && at.page == LAST_PAGE), "nextCursor": next,
        "revision": {"baseSha": at.base, "headSha": at.head},
        "patchesDeferred": deferred, "files": entries,
    });
    if deferred {
        value["patchesCursor"] = json!(at.encode()?);
    }
    if frame::fits(&value)? {
        Ok(value)
    } else {
        Err(ForgeError::PayloadTooLarge)
    }
}

/// The patches of the named files. A file whose patch GitHub withholds, or that no longer fits the
/// answer, is reported with its size, and the single-file read can still try it.
fn patches(files: Vec<File>, paths: &[String], at: &Position) -> Result<Value, ForgeError> {
    let wanted: Vec<&File> = (paths.iter())
        .map(|path| files.iter().find(|file| file.entry["path"] == json!(path)))
        .collect::<Option<_>>()
        .ok_or(ForgeError::BadRequest)?;
    let report = |file: &File| {
        json!({
            "path": file.entry["path"],
            "additions": file.entry["additions"], "deletions": file.entry["deletions"],
        })
    };
    // Measured with every file reported, so the report always has its room.
    let mut value = json!({
        "patch": "", "truncated": true, "nextCursor": null, "withheldFilesReadable": true,
        "revision": {"baseSha": at.base, "headSha": at.head},
        "omittedFileStats": wanted.iter().copied().map(report).collect::<Vec<_>>(),
    });
    let mut patch = String::new();
    let mut omitted = Vec::new();
    for file in wanted {
        let kept = patch.len();
        if file.readable {
            patch.push_str(&file.patch);
            value["patch"] = json!(patch);
            if frame::fits(&value)? {
                continue;
            }
            patch.truncate(kept);
        }
        omitted.push(report(file));
    }
    let complete = omitted.is_empty();
    value["patch"] = json!(patch);
    value["truncated"] = json!(!complete);
    value["omittedFileStats"] = json!(omitted);
    if complete && let Some(object) = value.as_object_mut() {
        object.remove("omittedFileStats");
        object.remove("withheldFilesReadable");
    }
    if frame::fits(&value)? {
        Ok(value)
    } else {
        Err(ForgeError::PayloadTooLarge)
    }
}

#[cfg(test)]
#[path = "diff_batch_tests.rs"]
mod tests;
