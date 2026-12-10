//! Diff mapping from gitCafePullRequestJson.ts.

use super::*;

fn quote_path(path: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    for c in path.chars() {
        let escape = match c {
            '"' => Some("\\\""),
            '\\' => Some("\\\\"),
            '\u{7}' => Some("\\a"),
            '\u{8}' => Some("\\b"),
            '\t' => Some("\\t"),
            '\n' => Some("\\n"),
            '\u{b}' => Some("\\v"),
            '\u{c}' => Some("\\f"),
            '\r' => Some("\\r"),
            _ => None,
        };
        if let Some(e) = escape {
            quoted = true;
            out.push_str(e);
        } else if (c as u32) < 32 || c == '\u{7f}' {
            quoted = true;
            out.push_str(&format!("\\{:03o}", c as u32));
        } else {
            out.push(c);
        }
    }
    if quoted { format!("\"{out}\"") } else { out }
}
fn nonnegative(v: &Value, k: &str) -> MappingResult<u64> {
    field(v, k)?
        .as_u64()
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or(())
}
fn optional_nonnegative(v: &Value, k: &str) -> MappingResult<u64> {
    if v.get(k).is_some() {
        nonnegative(v, k)
    } else {
        Ok(0)
    }
}
fn eof_marker(s: &str) -> bool {
    ["=", ">", "<"].contains(&s)
}
/// `toDiff` and `isEOFMarker`, gitCafePullRequestJson.ts:570,574.
pub(crate) fn to_diff(diff: &Value) -> MappingResult<Value> {
    let truncated = optional_bool(diff, "truncated")?.unwrap_or(false);
    let mut chunks = Vec::new();
    let mut omitted = Vec::new();
    for file in array(diff, "items")? {
        let path = nonempty(file, "path")?;
        let old = optional_string(file, "oldPath")?.unwrap_or(path);
        let status = match file.get("status") {
            None => None,
            Some(v) => Some(v.as_str().ok_or(())?),
        };
        if status.is_some_and(|s| {
            ![
                "added",
                "deleted",
                "modified",
                "typeChanged",
                "conflicted",
                "renamed",
                "copied",
            ]
            .contains(&s)
        }) {
            return Err(());
        }
        let additions = optional_nonnegative(file, "additions")?;
        let deletions = optional_nonnegative(file, "deletions")?;
        let binary = optional_bool(file, "binary")?.unwrap_or(false);
        let large = optional_bool(file, "tooLarge")?.unwrap_or(false);
        let omit = optional_bool(file, "hunksOmitted")?.unwrap_or(false);
        let submodule = optional_bool(file, "isSubmodule")?.unwrap_or(false);
        let old_oid = match file.get("oldOid") {
            None => None,
            Some(v) => Some(v.as_str().ok_or(())?),
        };
        let new_oid = match file.get("newOid") {
            None => None,
            Some(v) => Some(v.as_str().ok_or(())?),
        };
        let hunks = match file.get("hunks") {
            None => &[][..],
            Some(v) => v.as_array().ok_or(())?.as_slice(),
        };
        // Validate hunks even when binary or omitted: v1 decodes the entire payload before mapping.
        for h in hunks {
            for key in ["oldStart", "oldLines", "newStart", "newLines"] {
                nonnegative(h, key)?;
            }
            for l in array(h, "lines")? {
                string(l, "origin")?;
                string(l, "content")?;
            }
        }
        let a = quote_path(&format!("a/{old}"));
        let b = quote_path(&format!("b/{path}"));
        let before = if status == Some("added") {
            "/dev/null"
        } else {
            &a
        };
        let after = if status == Some("deleted") {
            "/dev/null"
        } else {
            &b
        };
        let mode = if submodule { "160000" } else { "100644" };
        let mut lines = vec![format!("diff --git {a} {b}")];
        if status == Some("added") {
            lines.push(format!("new file mode {mode}"));
        }
        if status == Some("deleted") {
            lines.push(format!("deleted file mode {mode}"));
        }
        if matches!(status, Some("renamed" | "copied")) {
            let action = if status == Some("renamed") {
                "rename"
            } else {
                "copy"
            };
            let changed =
                !hunks.is_empty() || additions > 0 || deletions > 0 || binary || large || omit;
            lines.push(format!(
                "similarity index {}%",
                if changed { 0 } else { 100 }
            ));
            lines.push(format!("{action} from {}", quote_path(old)));
            lines.push(format!("{action} to {}", quote_path(path)));
        }
        if binary {
            lines.push(format!("Binary files {before} and {after} differ"));
        } else if large || omit {
            omitted.push(json!({"path":path,"additions":additions,"deletions":deletions}));
        } else if submodule {
            let has_old = status != Some("added") && old_oid.is_some();
            let has_new = status != Some("deleted") && new_oid.is_some();
            lines.push(format!("--- {before}"));
            lines.push(format!("+++ {after}"));
            lines.push(format!(
                "@@ -{} +{} @@",
                if has_old { "1" } else { "0,0" },
                if has_new { "1" } else { "0,0" }
            ));
            if has_old {
                lines.push(format!("-Subproject commit {}", old_oid.ok_or(())?));
            }
            if has_new {
                lines.push(format!("+Subproject commit {}", new_oid.ok_or(())?));
            }
        } else {
            if !hunks.is_empty() {
                lines.push(format!("--- {before}"));
                lines.push(format!("+++ {after}"));
            }
            for h in hunks {
                lines.push(format!(
                    "@@ -{},{} +{},{} @@",
                    nonnegative(h, "oldStart")?,
                    nonnegative(h, "oldLines")?,
                    nonnegative(h, "newStart")?,
                    nonnegative(h, "newLines")?
                ));
                let entries = array(h, "lines")?;
                for (i, l) in entries.iter().enumerate() {
                    let origin = string(l, "origin")?;
                    let content = string(l, "content")?;
                    if eof_marker(origin) {
                        lines.push("\\ No newline at end of file".into());
                    } else {
                        lines.push(format!(
                            "{origin}{}",
                            content.strip_suffix('\n').unwrap_or(content)
                        ));
                        let next = entries
                            .get(i + 1)
                            .and_then(|v| v.get("origin"))
                            .and_then(Value::as_str)
                            .is_some_and(eof_marker);
                        if ["+", "-", " "].contains(&origin) && !content.ends_with('\n') && !next {
                            lines.push("\\ No newline at end of file".into());
                        }
                    }
                }
            }
        }
        chunks.push(lines.join("\n"));
    }
    let mut out = json!({"patch":if chunks.is_empty(){String::new()}else{format!("{}\n",chunks.join("\n"))},"truncated":truncated || !omitted.is_empty(),"nextCursor":null});
    if !omitted.is_empty() {
        out["omittedFileStats"] = json!(omitted);
    }
    Ok(out)
}
