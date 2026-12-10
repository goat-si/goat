//! Activity decoders adapted from `gitLabMergeRequestJson.ts`.
use super::super::model::{self, DiffRefs};
use serde_json::{Value, json};
use std::collections::HashSet;

fn text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}
fn actor(v: &Value) -> Value {
    model::decode_user(v)
        .ok()
        .and_then(|u| model::to_actor(Some(&u)))
        .map_or(Value::Null, |a| a.to_json())
}
fn valid_note(v: &Value, discussion: bool) -> bool {
    let Some(o) = v.as_object() else {
        return false;
    };
    if model::int(o, "id").is_err()
        || model::string(o, "created_at").is_err()
        || model::opt_string(o, "body").is_err()
        || o.get("system").is_some_and(|x| !x.is_boolean())
    {
        return false;
    }
    if !v["author"].is_null() && model::decode_user(&v["author"]).is_err() {
        return false;
    }
    let pos = &v["position"];
    if !pos.is_null() {
        let Some(p) = pos.as_object() else {
            return false;
        };
        if ["new_path", "old_path"]
            .iter()
            .any(|k| model::opt_string(p, k).is_err())
        {
            return false;
        }
        if discussion
            && (["position_type", "base_sha", "start_sha", "head_sha"]
                .iter()
                .any(|k| model::opt_string(p, k).is_err())
                || ["new_line", "old_line"]
                    .iter()
                    .any(|k| model::opt_int(p, k).is_err()))
        {
            return false;
        }
    }
    if discussion {
        o.get("resolvable").is_none_or(Value::is_boolean) && model::opt_bool(o, "resolved").is_ok()
    } else {
        model::opt_string(o, "type").is_ok()
    }
}
fn comment(v: &Value) -> Value {
    json!({"id":v["id"].to_string(),"author":actor(&v["author"]),"body":v["body"].as_str().unwrap_or(""),"createdAt":v["created_at"],"url":null})
}
pub(super) fn notes(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .filter(|v| valid_note(v, false) && v["system"] != true && text(&v["body"]).is_some())
        .map(|v| {
            let mut c = comment(v);
            c["kind"] = json!(if text(&v["type"]) == Some("DiffNote") {
                "review-comment"
            } else {
                "issue-comment"
            });
            c["path"] = json!(
                text(&v["position"]["new_path"]).or_else(|| text(&v["position"]["old_path"]))
            );
            c["reviewState"] = Value::Null;
            c
        })
        .collect()
}
fn valid_commit(v: &Value) -> bool {
    let Some(o) = v.as_object() else {
        return false;
    };
    if text(&v["id"]).is_none()
        || [
            "title",
            "committed_date",
            "created_at",
            "author_name",
            "author_email",
        ]
        .iter()
        .any(|k| model::opt_string(o, k).is_err())
    {
        return false;
    }
    if o.get("parent_ids")
        .is_some_and(|p| !p.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
    {
        return false;
    }
    if !v["stats"].is_null() {
        let Some(stats) = v["stats"].as_object() else {
            return false;
        };
        if ["additions", "deletions"]
            .iter()
            .any(|k| stats.get(*k).is_some_and(|n| model::as_int(n).is_err()))
        {
            return false;
        }
    }
    true
}
pub(super) fn commits(rows: &[Value]) -> Vec<Value> {
    rows.iter().rev().filter_map(|v| {
        if !valid_commit(v) { return None; }
        let id = text(&v["id"])?;
        let date = text(&v["committed_date"]).or_else(|| text(&v["created_at"]))?;
        let name = text(&v["author_name"]);
        let login = name.or_else(||text(&v["author_email"]));
        let authors = login.map(|l| vec![json!({"login":l,"name":name,"avatarUrl":null})]).unwrap_or_default();
        let mut c = json!({"oid":id,"messageHeadline":v["title"].as_str().unwrap_or(""),"committedDate":date,"authors":authors});
        if v["stats"].is_object() { c["additions"] = json!(v["stats"]["additions"].as_i64().unwrap_or(0).max(0)); c["deletions"] = json!(v["stats"]["deletions"].as_i64().unwrap_or(0).max(0)); }
        Some(c)
    }).collect()
}
pub(super) fn discussions(
    rows: &[Value],
    current: Option<&DiffRefs>,
) -> (Vec<Value>, HashSet<String>) {
    let mut threads = vec![];
    let mut findings = HashSet::new();
    for d in rows {
        let Some(id) = d["id"].as_str() else {
            continue;
        };
        let Some(raw) = d["notes"].as_array() else {
            continue;
        };
        if !raw.iter().all(|n| valid_note(n, true)) {
            continue;
        }
        let notes: Vec<_> = raw.iter().filter(|n| n["system"] != true).collect();
        let Some(root) = notes.first() else {
            continue;
        };
        let p = &root["position"];
        let (path, line, side, outdated) = if p.is_null() {
            if root["resolvable"] != true {
                continue;
            }
            if root["resolved"] != true {
                findings.insert(root["id"].to_string());
            }
            (None, None, "right", false)
        } else {
            let kind = p["position_type"].as_str().unwrap_or("");
            let left = kind == "text" && p["new_line"].is_null();
            let path = match kind {
                "text" => text(&p[if left { "old_path" } else { "new_path" }]),
                "file" | "image" => text(&p["new_path"]).or_else(|| text(&p["old_path"])),
                _ => None,
            };
            let Some(path) = path else {
                continue;
            };
            let line = if kind == "text" {
                p[if left { "old_line" } else { "new_line" }]
                    .as_i64()
                    .filter(|n| *n > 0)
            } else {
                None
            };
            let outdated = current.is_some_and(|c| {
                match (
                    p["base_sha"].as_str(),
                    p["start_sha"].as_str(),
                    p["head_sha"].as_str(),
                ) {
                    (Some(b), Some(s), Some(h))
                        if !b.is_empty() && !s.is_empty() && !h.is_empty() =>
                    {
                        b != c.base_sha || s != c.start_sha || h != c.head_sha
                    }
                    _ => false,
                }
            });
            (
                Some(path),
                line,
                if left { "left" } else { "right" },
                outdated,
            )
        };
        threads.push(json!({"id":id,"path":path,"line":line,"side":side,"isResolved":root["resolved"] == true,"isOutdated":outdated,"comments":notes.iter().map(|n|comment(n)).collect::<Vec<_>>()}));
    }
    (threads, findings)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bad_entries_are_dropped_and_commit_order_is_reversed() {
        let rows = vec![
            json!({"id":1,"created_at":"today","body":"ok","author":{"username":9}}),
            json!({"id":2,"created_at":"today","body":"ok"}),
        ];
        assert_eq!(notes(&rows).len(), 1);
        let rows = vec![
            json!({"id":"a","created_at":"first"}),
            json!({"id":"b","created_at":"second"}),
            json!({"id":"c","created_at":"third","stats":{"additions":"bad"}}),
        ];
        let actual = commits(&rows);
        assert_eq!(actual.len(), 2);
        assert_eq!(actual[0]["oid"], "b");
        assert_eq!(actual[1]["oid"], "a");
    }
}
