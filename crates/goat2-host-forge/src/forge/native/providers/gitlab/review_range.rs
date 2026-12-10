//! Range positions and paged diffs, ported from `gitLabLineRange.ts` and `gitLabInput.ts`.

use super::super::{Call, api::GlError, reads};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

type Patches = HashMap<(String, String), String>;

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, GlError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or(GlError::Decode)
}

/// v1 `gitLabReviewPositionLines`.
pub(super) fn add_lines(result: &mut Value, position: &Value) -> Result<(), GlError> {
    match text(position, "kind")? {
        "added" => result["new_line"] = position.get("newLine").cloned().ok_or(GlError::Decode)?,
        "deleted" => {
            result["old_line"] = position.get("oldLine").cloned().ok_or(GlError::Decode)?
        }
        "context" => {
            result["old_line"] = position.get("oldLine").cloned().ok_or(GlError::Decode)?;
            result["new_line"] = position.get("newLine").cloned().ok_or(GlError::Decode)?;
        }
        _ => return Err(GlError::Decode),
    }
    Ok(())
}

/// v1 `gitLabPatchCovering`; read failures intentionally drop the entire collected patch.
pub(super) async fn patches(call: &Call, comments: &[Value]) -> Patches {
    collect_patches(call, comments).await.unwrap_or_default()
}

async fn collect_patches(call: &Call, comments: &[Value]) -> Result<Patches, GlError> {
    let mut wanted = HashSet::new();
    for comment in comments {
        let Some(start) = comment.get("startPosition") else {
            continue;
        };
        let position = comment.get("position").ok_or(GlError::Decode)?;
        if text(start, "kind")? == "context" && text(position, "kind")? == "context" {
            continue;
        }
        let path = text(comment, "path")?;
        let old = comment
            .get("oldPath")
            .and_then(Value::as_str)
            .unwrap_or(path);
        wanted.insert((old.to_owned(), path.to_owned()));
    }
    let mut found = Patches::new();
    let mut page = 1;
    while !wanted.is_empty() {
        let path = format!("{}/diffs?per_page=30&page={page}", reads::mr_path(call));
        let value = call.api.get_json(&path).await?;
        let list = value.as_array().ok_or(GlError::Decode)?;
        for entry in list {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let (Some(old), Some(new)) = (
                obj.get("old_path").and_then(Value::as_str),
                obj.get("new_path").and_then(Value::as_str),
            ) else {
                continue;
            };
            if ["a_mode", "b_mode", "diff"]
                .iter()
                .any(|k| obj.get(*k).is_some_and(|v| !v.is_null() && !v.is_string()))
                || ["new_file", "renamed_file", "deleted_file"]
                    .iter()
                    .any(|k| obj.get(*k).is_some_and(|v| !v.is_boolean()))
                || ["too_large", "collapsed"]
                    .iter()
                    .any(|k| obj.get(*k).is_some_and(|v| !v.is_null() && !v.is_boolean()))
            {
                continue;
            }
            let key = (old.to_owned(), new.to_owned());
            if wanted.remove(&key) {
                found.insert(
                    key,
                    obj.get("diff")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                );
            }
        }
        if list.len() < 30 {
            break;
        }
        page += 1;
    }
    Ok(found)
}

fn counters(patch: &str, pos: &Value) -> Option<(i64, i64)> {
    let kind = pos.get("kind")?.as_str()?;
    if kind == "context" {
        return Some((pos.get("oldLine")?.as_i64()?, pos.get("newLine")?.as_i64()?));
    }
    let regex = regex::Regex::new(r"^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@").ok()?;
    let (mut old, mut new) = (0, 0);
    for line in patch.lines() {
        if let Some(hunk) = regex.captures(line) {
            old = hunk[1].parse().ok()?;
            new = hunk[2].parse().ok()?;
        } else if line.starts_with('+') {
            if kind == "added" && pos.get("newLine")?.as_i64()? == new {
                return Some((old, new));
            }
            new += 1;
        } else if line.starts_with('-') {
            if kind == "deleted" && pos.get("oldLine")?.as_i64()? == old {
                return Some((old, new));
            }
            old += 1;
        } else if line.starts_with(' ') {
            old += 1;
            new += 1;
        }
    }
    None
}

fn range_end(hash: &str, position: &Value, patch: &str) -> Result<Value, GlError> {
    let mut end = json!({});
    add_lines(&mut end, position)?;
    let old_line = end.get("old_line").and_then(Value::as_i64).unwrap_or(0);
    let new_line = end.get("new_line").and_then(Value::as_i64).unwrap_or(0);
    let (old, new) = counters(patch, position).unwrap_or((old_line, new_line));
    end["line_code"] = json!(format!("{hash}_{old}_{new}"));
    end["type"] = match text(position, "kind")? {
        "added" => json!("new"),
        "deleted" => json!("old"),
        _ => Value::Null,
    };
    Ok(end)
}

/// v1 `gitLabLineRange` SHA-1 path codes and endpoints.
pub(super) fn line_range(
    path: &str,
    old: &str,
    start: &Value,
    end: &Value,
    patches: &Patches,
) -> Result<Option<Value>, GlError> {
    let digest = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, path.as_bytes());
    let hash: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    let patch = patches
        .get(&(old.to_owned(), path.to_owned()))
        .map(String::as_str)
        .unwrap_or("");
    let start = range_end(&hash, start, patch)?;
    let end = range_end(&hash, end, patch)?;
    if start["line_code"] == end["line_code"] {
        Ok(None)
    } else {
        Ok(Some(json!({"start":start,"end":end})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_codes_follow_both_hunk_counters() {
        let patch = "@@ -5,2 +5,3 @@\n-old\n+new\n+extra\n same\n";
        let deleted = json!({"kind":"deleted", "oldLine":5});
        let added = json!({"kind":"added", "newLine":6});
        assert_eq!(counters(patch, &deleted), Some((5, 5)));
        assert_eq!(counters(patch, &added), Some((6, 6)));
        let mut patches = Patches::new();
        patches.insert(("old.rs".into(), "new.rs".into()), patch.into());
        let range = line_range("new.rs", "old.rs", &deleted, &added, &patches)
            .unwrap()
            .unwrap();
        assert!(
            range["start"]["line_code"]
                .as_str()
                .unwrap()
                .ends_with("_5_5")
        );
        assert!(
            range["end"]["line_code"]
                .as_str()
                .unwrap()
                .ends_with("_6_6")
        );
    }

    #[test]
    fn absent_diff_falls_back_and_equal_ends_omit_range() {
        let added = json!({"kind":"added", "newLine":9});
        let same = line_range("x", "x", &added, &added, &Patches::new()).unwrap();
        assert_eq!(same, None);
        let deleted = json!({"kind":"deleted", "oldLine":2});
        let range = line_range("x", "x", &deleted, &added, &Patches::new())
            .unwrap()
            .unwrap();
        assert!(
            range["start"]["line_code"]
                .as_str()
                .unwrap()
                .ends_with("_2_0")
        );
        assert!(
            range["end"]["line_code"]
                .as_str()
                .unwrap()
                .ends_with("_0_9")
        );
    }
}
