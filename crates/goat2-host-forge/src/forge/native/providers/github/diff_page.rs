//! GitHub files API rows rendered as unified patch sections, as in v1 `toFilesPatch`.

use crate::forge::native::providers::shared::patch_paths::quote_git_patch_path as quote_path;
use serde_json::{Value, json};

/// Decode a page of API file rows; invalid rows are omitted, but still count for pagination.
pub(crate) fn files_page(rows: &[Value], page: u32) -> Value {
    let mut patch = String::new();
    let mut omitted = Vec::new();
    for row in rows {
        let Some(name) = row.get("filename").and_then(Value::as_str) else {
            continue;
        };
        if ["status", "previous_filename", "patch"]
            .iter()
            .any(|k| row.get(k).is_some_and(|v| !v.is_null() && !v.is_string()))
            || ["additions", "deletions"].iter().any(|k| {
                row.get(k)
                    .is_some_and(|v| !v.is_null() && v.as_i64().is_none())
            })
        {
            continue;
        }
        let status = row["status"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let hunks = row["patch"].as_str().unwrap_or("");
        let additions = row["additions"].as_i64().unwrap_or(0);
        let deletions = row["deletions"].as_i64().unwrap_or(0);
        if hunks.is_empty() && (additions.saturating_add(deletions) > 0 || status == "modified") {
            omitted.push(json!({"path":name,"additions":additions,"deletions":deletions}));
        }
        let old = if status == "renamed" {
            row["previous_filename"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(name)
        } else {
            name
        };
        patch.push_str(&format!(
            "diff --git {} {}\n",
            quote_path(&format!("a/{old}")),
            quote_path(&format!("b/{name}"))
        ));
        if status == "added" {
            patch.push_str("new file mode 100644\n");
        }
        if status == "removed" {
            patch.push_str("deleted file mode 100644\n");
        }
        if status == "renamed" {
            let similarity = if !hunks.is_empty() || additions.saturating_add(deletions) > 0 {
                0
            } else {
                100
            };
            patch.push_str(&format!(
                "similarity index {similarity}%\nrename from {}\nrename to {}\n",
                quote_path(old),
                quote_path(name)
            ));
        }
        let a = if status == "added" {
            "/dev/null".into()
        } else {
            quote_path(&format!("a/{old}"))
        };
        let b = if status == "removed" {
            "/dev/null".into()
        } else {
            quote_path(&format!("b/{name}"))
        };
        patch.push_str(&format!("--- {a}\n+++ {b}\n"));
        if !hunks.is_empty() {
            patch.push_str(hunks);
            if !hunks.ends_with('\n') {
                patch.push('\n');
            }
        }
    }
    let more = rows.len() >= 30;
    let mut result = json!({"patch":patch,"truncated":!omitted.is_empty() || (more && page >= 100),"nextCursor":if more && page < 100 { Some((page+1).to_string()) } else { None }});
    if !omitted.is_empty() {
        result["omittedFileStats"] = json!(omitted);
    }
    result
}
