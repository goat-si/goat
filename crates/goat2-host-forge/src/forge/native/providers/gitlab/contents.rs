//! File contents (v1 `GitLabPullRequestCli.ts` `getMergeRequestDiffFileContents`).
use super::{
    Call, ContentsParams,
    api::{GlError, encode_component},
    diff, reads,
};
use crate::forge::ForgeError;
use serde_json::{Value, json};

/// `drivers/pr-reads.ts` `contents`: find the file pair before reading its revisions.
pub(crate) async fn contents(call: &Call, params: &ContentsParams) -> Result<Value, GlError> {
    let commit = diff::scoped_commit(call, params.commit.as_deref()).await?;
    let mut page = 1usize;
    loop {
        if page > 101 {
            return Err(ForgeError::PayloadTooLarge.into());
        }
        let slice = diff::diff_page(call, commit.as_deref(), page).await?;
        if slice
            .files
            .iter()
            .any(|(old, new)| old == &params.old_path && new == &params.new_path)
        {
            break;
        }
        let Some(next) = slice.next else {
            return Err(ForgeError::NotFound.into());
        };
        page = next.parse().map_err(|_| GlError::Transport)?;
    }
    let refs = match commit.as_deref() {
        Some(c) => reads::commit_diff_refs(call, c, params.change_type == "new")
            .await
            .map_err(diff::read_error)?,
        None => reads::diff_refs(call).await.map_err(diff::read_error)?,
    };
    let old = async {
        if params.change_type == "new" {
            Ok(String::new())
        } else {
            read_file(call, &refs.base_sha, &params.old_path).await
        }
    };
    let new = async {
        if params.change_type == "deleted" {
            Ok(String::new())
        } else {
            read_file(call, &refs.head_sha, &params.new_path).await
        }
    };
    let (old, new) = futures_util::try_join!(old, new)?;
    Ok(json!({"oldContents":old,"newContents":new}))
}

/// `getMergeRequestDiffFileContents` reads raw text with a 1 MiB cap.
async fn read_file(call: &Call, revision: &str, path: &str) -> Result<String, GlError> {
    let path = format!(
        "{}/repository/files/{}/raw?ref={}",
        reads::project(call),
        encode_component(path),
        encode_component(revision)
    );
    let answer = match call.api.get_capped(&path, 1024 * 1024).await {
        Err(GlError::TooLarge) => return Err(GlError::Transport),
        other => other.map_err(diff::read_error)?,
    };
    let text = answer.text()?;
    if text.contains('\0') {
        return Err(GlError::Transport);
    }
    Ok(text.to_owned())
}
