//! GitLab diff pages (v1 `GitLabPullRequestCli.ts` `diffPage` and `getMergeRequestDiff`).
use super::{Call, DiffParams, api::GlError, reads};
use crate::forge::ForgeError;
use serde_json::{Value, json};

pub(crate) struct Page {
    pub patch: String,
    pub truncated: bool,
    pub next: Option<String>,
    pub files: Vec<(String, String)>,
}

/// `pr-reads.ts` `scopedCommit` resolves a unique prefix against the timeline.
pub(crate) async fn scoped_commit(
    call: &Call,
    commit: Option<&str>,
) -> Result<Option<String>, GlError> {
    let Some(commit) = commit else {
        return Ok(None);
    };
    if !(7..=64).contains(&commit.len()) || !commit.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(ForgeError::NotFound.into());
    }
    let timeline = super::timeline::timeline(call).await?;
    let wanted = commit.to_ascii_lowercase();
    let matches: Vec<_> = timeline
        .get("commits")
        .and_then(Value::as_array)
        .ok_or(GlError::Decode)?
        .iter()
        .filter_map(|c| c.get("oid").and_then(Value::as_str))
        .filter(|s| s.to_ascii_lowercase().starts_with(&wanted))
        .collect();
    match matches.as_slice() {
        [value] => Ok(Some((*value).to_owned())),
        _ => Err(ForgeError::NotFound.into()),
    }
}

/// `drivers/pr-reads.ts` `diff`: GitLab does not support path-specific diff reads.
pub(crate) async fn diff(call: &Call, params: &DiffParams) -> Result<Value, GlError> {
    if params.path.is_some() {
        return Err(ForgeError::Unavailable.into());
    }
    let commit = scoped_commit(call, params.commit.as_deref()).await?;
    let page = match params.cursor.as_deref() {
        None => 1,
        Some(s)
            if !s.is_empty()
                && s.len() <= 7
                && !s.starts_with('0')
                && s.bytes().all(|b| b.is_ascii_digit()) =>
        {
            s.parse().map_err(|_| GlError::Decode)?
        }
        Some(_) => return Err(GlError::Transport),
    };
    let result = diff_page(call, commit.as_deref(), page).await?;
    Ok(json!({"patch":result.patch,"truncated":result.truncated,"nextCursor":result.next}))
}

/// `GitLabPullRequestCli.ts` `diffPage`, including the GitLab <15.7 fallback.
pub(crate) async fn diff_page(
    call: &Call,
    commit: Option<&str>,
    page: usize,
) -> Result<Page, GlError> {
    let size = if commit.is_some() { 100 } else { 30 };
    let endpoint = match commit {
        Some(c) => format!("{}/repository/commits/{c}/diff", reads::project(call)),
        None => format!("{}/diffs", reads::mr_path(call)),
    };
    let path = format!("{endpoint}?per_page={size}&page={page}");
    let (value, legacy) = match call.api.get(&path).await {
        Ok(answer) => (answer.json()?, false),
        Err(error) if error.is_not_found() && commit.is_none() && page == 1 => (
            call.api
                .get_json(&format!(
                    "{}/changes?access_raw_diffs=true",
                    reads::mr_path(call)
                ))
                .await
                .map_err(read_error)?,
            true,
        ),
        Err(error) => return Err(read_error(error)),
    };
    let (entries, overflow) = if legacy {
        let object = value.as_object().ok_or(GlError::Decode)?;
        let changes = object
            .get("changes")
            .and_then(Value::as_array)
            .ok_or(GlError::Decode)?;
        let overflow = match object.get("overflow") {
            None => false,
            Some(Value::Bool(b)) => *b,
            _ => return Err(GlError::Decode),
        };
        let count = match object.get("changes_count") {
            None | Some(Value::Null) => false,
            Some(Value::String(s)) => s.ends_with('+'),
            _ => return Err(GlError::Decode),
        };
        (changes, overflow || count)
    } else {
        (value.as_array().ok_or(GlError::Decode)?, false)
    };
    let mut sections = Vec::new();
    let mut files = Vec::new();
    let mut truncated = overflow;
    for entry in entries {
        match file_patch(entry) {
            Some((patch, pair, incomplete)) => {
                sections.push(patch);
                files.push(pair);
                truncated |= incomplete;
            }
            None => truncated = true,
        }
    }
    let mut patch = sections.join("\n");
    if !patch.is_empty() && !patch.ends_with('\n') {
        patch.push('\n');
    }
    Ok(Page {
        patch,
        truncated,
        next: (!legacy && entries.len() >= size).then(|| (page + 1).to_string()),
        files,
    })
}

/// `gitLabMergeRequestJson.ts` `mergeRequestPatch` and `gitPatchPath.ts` `quoteGitPatchPath`.
fn file_patch(entry: &Value) -> Option<(String, (String, String), bool)> {
    let o = entry.as_object()?;
    let old = o.get("old_path")?.as_str()?;
    let new = o.get("new_path")?.as_str()?;
    let string = |key| match o.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(s)) => Some(Some(s.as_str())),
        _ => None,
    };
    let boolean = |key, nullable| match o.get(key) {
        None => Some(false),
        Some(Value::Null) if nullable => Some(false),
        Some(Value::Bool(b)) => Some(*b),
        _ => None,
    };
    let amode = string("a_mode")?;
    let bmode = string("b_mode")?;
    let hunks = string("diff")?.unwrap_or("");
    let added = boolean("new_file", false)?;
    let deleted = boolean("deleted_file", false)?;
    let renamed = boolean("renamed_file", false)?;
    let large = boolean("too_large", true)?;
    let collapsed = boolean("collapsed", true)?;
    let mut lines = vec![format!(
        "diff --git {} {}",
        quote(&format!("a/{old}")),
        quote(&format!("b/{new}"))
    )];
    if added {
        lines.push(format!("new file mode {}", bmode.unwrap_or("100644")));
    }
    if deleted {
        lines.push(format!("deleted file mode {}", amode.unwrap_or("100644")));
    }
    if renamed {
        lines.push(format!(
            "similarity index {}%",
            if !hunks.is_empty() || large || collapsed {
                0
            } else {
                100
            }
        ));
        lines.push(format!("rename from {}", quote(old)));
        lines.push(format!("rename to {}", quote(new)));
    }
    lines.push(format!(
        "--- {}",
        if added {
            "/dev/null".to_owned()
        } else {
            quote(&format!("a/{old}"))
        }
    ));
    lines.push(format!(
        "+++ {}",
        if deleted {
            "/dev/null".to_owned()
        } else {
            quote(&format!("b/{new}"))
        }
    ));
    let mut patch = lines.join("\n");
    if !hunks.is_empty() {
        patch.push('\n');
        patch.push_str(hunks);
        if !patch.ends_with('\n') {
            patch.push('\n');
        }
    }
    let pair = if added {
        (new.to_owned(), new.to_owned())
    } else if deleted {
        (old.to_owned(), old.to_owned())
    } else {
        (old.to_owned(), new.to_owned())
    };
    Some((patch, pair, hunks.is_empty() && (large || collapsed)))
}
fn quote(path: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    for ch in path.chars() {
        match ch {
            '"' => {
                out.push_str("\\\"");
                quoted = true;
            }
            '\\' => {
                out.push_str("\\\\");
                quoted = true;
            }
            '\u{7}' => {
                out.push_str("\\a");
                quoted = true;
            }
            '\u{8}' => {
                out.push_str("\\b");
                quoted = true;
            }
            '\t' => {
                out.push_str("\\t");
                quoted = true;
            }
            '\n' => {
                out.push_str("\\n");
                quoted = true;
            }
            '\u{b}' => {
                out.push_str("\\v");
                quoted = true;
            }
            '\u{c}' => {
                out.push_str("\\f");
                quoted = true;
            }
            '\r' => {
                out.push_str("\\r");
                quoted = true;
            }
            c if c < ' ' || c == '\u{7f}' => {
                out.push_str(&format!("\\{:03o}", c as u32));
                quoted = true;
            }
            c => out.push(c),
        }
    }
    if quoted { format!("\"{out}\"") } else { out }
}

/// CLI read errors are wrapped by `gitLabProviderFailure` before helper mapping.
pub(crate) fn read_error(error: GlError) -> GlError {
    match error {
        GlError::Http { status: 401 } => GlError::Transport,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn patch_quotes_paths_and_preserves_rename_and_truncation() {
        let input = json!({"old_path":"a\tb", "new_path":"new\nname", "renamed_file":true,"collapsed":true});
        let (patch, pair, truncated) = file_patch(&input).unwrap();
        assert_eq!(
            patch,
            "diff --git \"a/a\\tb\" \"b/new\\nname\"\nsimilarity index 0%\nrename from \"a\\tb\"\nrename to \"new\\nname\"\n--- \"a/a\\tb\"\n+++ \"b/new\\nname\""
        );
        assert_eq!(pair, ("a\tb".into(), "new\nname".into()));
        assert!(truncated);
        assert!(file_patch(&json!({"old_path":"a","new_path":"b","new_file":null})).is_none());
    }
}
