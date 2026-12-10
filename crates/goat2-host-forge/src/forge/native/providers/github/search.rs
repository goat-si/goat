//! Cross-repository search and per-credential coverage cache.
use super::{identity::routing_identity, list::rows, transport::Ctx};
use crate::forge::ForgeError;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

#[derive(Default)]
struct Coverage(Mutex<CoverageEntries>);
#[derive(Default)]
struct CoverageEntries {
    entries: HashMap<(String, String, String), u64>,
    order: VecDeque<(String, String, String)>,
}
impl CoverageEntries {
    fn set(&mut self, key: (String, String, String), now: u64) {
        self.order.retain(|entry| entry != &key);
        self.entries.insert(key.clone(), now);
        self.order.push_back(key);
        while self.order.len() > 4096 {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
    }
}
fn key(cx: &Ctx, repo: &str) -> (String, String, String) {
    (
        cx.scope().into(),
        cx.host.to_lowercase(),
        repo.to_lowercase(),
    )
}
fn text<'a>(p: &'a Value, name: &str) -> Result<&'a str, ForgeError> {
    p.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::Transport)
}
fn valid_repo(s: &str) -> bool {
    let parts: Vec<_> = s.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}
fn valid_viewer(value: &str) -> bool {
    let base = value.strip_suffix("[bot]").unwrap_or(value);
    !base.is_empty()
        && base.len() <= 39
        && base.as_bytes()[0].is_ascii_alphanumeric()
        && base.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
fn strings(
    p: &Value,
    field: &str,
    max: usize,
    valid: impl Fn(&str) -> bool,
) -> Result<Vec<String>, ForgeError> {
    let Some(v) = p.get(field) else {
        return Ok(Vec::new());
    };
    let a = v
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= max)
        .ok_or(ForgeError::Transport)?;
    a.iter()
        .map(|v| {
            v.as_str()
                .filter(|s| valid(s))
                .map(str::to_owned)
                .ok_or(ForgeError::Transport)
        })
        .collect()
}
fn scope_hash(
    p: &Value,
    repositories: &[String],
    organizations: &[String],
) -> Result<String, ForgeError> {
    let sorted = |values: &[String]| {
        let mut x: Vec<_> = values.iter().map(|v| v.to_lowercase()).collect();
        x.sort();
        x.dedup();
        x
    };
    let bytes = serde_json::to_vec(&json!([
        text(p, "scopeId")?,
        text(p, "relation")?,
        text(p, "state")?,
        sorted(repositories),
        sorted(organizations),
        p["query"].as_str().unwrap_or("").trim()
    ]))
    .map_err(|_| ForgeError::Transport)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

pub(crate) async fn rpc_search(cx: &Ctx, p: &Value) -> Result<Value, ForgeError> {
    let object = p.as_object().ok_or(ForgeError::Transport)?;
    if object.keys().any(|k| {
        ![
            "cwd",
            "host",
            "scopeId",
            "relation",
            "state",
            "repositories",
            "organizations",
            "query",
            "limit",
            "cursor",
        ]
        .contains(&k.as_str())
    }) {
        return Err(ForgeError::Transport);
    }
    let _ = text(p, "cwd")?;
    let host = text(p, "host")?;
    let scope = text(p, "scopeId")?;
    if !rows::metadata(host)
        || !rows::metadata(scope)
        || host.to_lowercase() != cx.host.to_lowercase()
    {
        return Err(ForgeError::Transport);
    }
    let relation = text(p, "relation")?;
    let state = text(p, "state")?;
    if ![
        "all",
        "involved",
        "authored",
        "review-requested",
        "assigned",
    ]
    .contains(&relation)
        || !["all", "open", "closed", "merged"].contains(&state)
    {
        return Err(ForgeError::Transport);
    }
    let repositories = strings(p, "repositories", 25, valid_repo)?;
    let organizations = strings(p, "organizations", 10, |s| {
        !s.is_empty()
            && s.len() <= 39
            && s.bytes()
                .enumerate()
                .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && b == b'-'))
    })?;
    if relation == "all" && repositories.is_empty() && organizations.is_empty() {
        return Err(ForgeError::Transport);
    }
    let limit = p["limit"]
        .as_u64()
        .filter(|x| (1..=50).contains(x))
        .ok_or(ForgeError::Transport)? as usize;
    if let Some(query) = p.get("query") {
        let q = query.as_str().ok_or(ForgeError::Transport)?;
        if q.is_empty() || q.trim() != q || q.encode_utf16().count() > 200 {
            return Err(ForgeError::Transport);
        }
    }
    let hash = scope_hash(p, &repositories, &organizations)?;
    let cursor = p.get("cursor");
    let mut seen = HashSet::new();
    if let Some(c) = cursor {
        let cobj = c.as_object().ok_or(ForgeError::Transport)?;
        if cobj.len() != 3
            || c["scopeHash"] != hash
            || !c["updatedBefore"]
                .as_str()
                .is_some_and(goat2_contracts::serde_util::is_rfc3339)
        {
            return Err(ForgeError::Transport);
        }
        let entries = c["seenAt"]
            .as_array()
            .filter(|a| a.len() <= 128)
            .ok_or(ForgeError::Transport)?;
        for entry in entries {
            let repo = text(entry, "repository")?;
            let n = entry["number"]
                .as_u64()
                .filter(|n| *n > 0 && *n <= u32::MAX as u64)
                .ok_or(ForgeError::Transport)?;
            if !valid_repo(repo) || entry.as_object().is_none_or(|o| o.len() != 2) {
                return Err(ForgeError::Transport);
            }
            seen.insert(format!("{}#{n}", repo.to_lowercase()));
        }
    }
    let viewer = if relation == "all" {
        String::new()
    } else {
        routing_identity(cx, false)
            .await
            .map_err(|e| rows::failure(&e))?
            .viewer
    };
    if relation != "all" && !valid_viewer(&viewer) {
        return Err(ForgeError::Transport);
    }
    let mut q = vec!["is:pr".to_owned()];
    match state {
        "open" => q.push("is:open".into()),
        "closed" => q.extend(["is:closed".into(), "is:unmerged".into()]),
        "merged" => q.push("is:merged".into()),
        _ => {}
    }
    if relation != "all" {
        let qualifier = match relation {
            "involved" => "involves",
            "authored" => "author",
            "assigned" => "assignee",
            _ => "review-requested",
        };
        q.push(format!("{qualifier}:{viewer}"));
    }
    if let Some(query) = p["query"].as_str() {
        q.push(format!(
            "\"{}\"",
            query.trim().replace('\\', "\\\\").replace('"', "\\\"")
        ));
    }
    if let Some(c) = cursor {
        q.push(
            format!(
                "updated:<= {}",
                c["updatedBefore"].as_str().unwrap_or_default()
            )
            .replace("<= ", "<="),
        );
    }
    q.push("sort:updated-desc".into());
    q.extend(repositories.iter().map(|r| format!("repo:{r}")));
    q.extend(organizations.iter().map(|r| format!("org:{r}")));
    let q = q.join(" ");
    let page = rows::search_pages(
        cx,
        &q,
        limit + 1 + seen.len(),
        "searchPullRequestsAcross",
        true,
        true,
    )
    .await
    .map_err(|e| rows::failure(&e))?;
    let boundary = cursor.and_then(|c| c["updatedBefore"].as_str());
    let valid_count = page.rows.iter().filter(|r| rows::repo(r).is_some()).count();
    let mut filtered: Vec<_> = page
        .rows
        .into_iter()
        .filter(|row| {
            let identity =
                rows::repo(row).map(|r| format!("{}#{}", r.trim().to_lowercase(), row["number"]));
            !(row["updatedAt"].as_str() == boundary && identity.is_some_and(|i| seen.contains(&i)))
        })
        .filter(|row| rows::repo(row).is_some())
        .collect();
    let removed = valid_count.saturating_sub(filtered.len());
    let truncated = page.truncated || page.short || page.raw_count.saturating_sub(removed) > limit;
    filtered.truncate(limit);
    let cache = cx.shared.extension::<Coverage>();
    {
        let mut entries = cache
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for row in &filtered {
            if let Some(r) = rows::repo(row) {
                entries.set(key(cx, r), cx.now());
            }
        }
    }
    let answered: HashSet<String> = filtered
        .iter()
        .filter_map(rows::repo)
        .map(str::to_lowercase)
        .collect();
    let mut unresolved = Vec::new();
    // The helper's coverage probes run concurrently; replay them sequentially in request order.
    for repo in &repositories {
        if answered.contains(&repo.to_lowercase()) {
            continue;
        }
        if cursor.is_none() && truncated {
            unresolved.push(repo.clone());
            continue;
        }
        let cached = {
            let entries = cache
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            entries
                .entries
                .get(&key(cx, repo))
                .is_some_and(|at| cx.now().saturating_sub(*at) < 3_600_000)
        };
        if cached {
            continue;
        }
        let probe = rows::search_pages(
            cx,
            &format!("is:pr sort:updated-desc repo:{repo}"),
            1,
            "searchPullRequestsCoverage",
            true,
            false,
        )
        .await;
        if let Err(e) = &probe
            && let Some(error) = e.fence()
        {
            return Err(error);
        }
        if probe.is_ok_and(|p| p.raw_count > 0) {
            let mut entries = cache
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            entries.set(key(cx, repo), cx.now());
        } else {
            unresolved.push(repo.clone());
        }
    }
    let mut delivered = HashSet::new();
    let mut items = Vec::new();
    for row in filtered {
        let repo = rows::repo(&row).ok_or(ForgeError::Transport)?;
        if !valid_repo(repo) {
            return Err(ForgeError::Transport);
        }
        let item = rows::summary(cx, repo, &row)?;
        if delivered.insert(format!("{}#{}", repo.to_lowercase(), item["number"])) {
            items.push(item);
        }
    }
    let mut result =
        json!({"scopeId":scope,"host":host,"query":q,"items":items,"truncated":truncated});
    if !unresolved.is_empty() {
        result["unresolved"] = json!(unresolved);
    }
    if truncated && !items.is_empty() {
        let at = items
            .iter()
            .filter_map(|r| r["updatedAt"].as_str())
            .min()
            .ok_or(ForgeError::Transport)?;
        let mut boundary_items = Vec::new();
        let mut identities = HashSet::new();
        if let Some(c) = cursor.filter(|c| c["updatedBefore"] == at) {
            for entry in c["seenAt"].as_array().into_iter().flatten() {
                let id = format!(
                    "{}#{}",
                    entry["repository"]
                        .as_str()
                        .unwrap_or_default()
                        .to_lowercase(),
                    entry["number"]
                );
                if identities.insert(id) {
                    boundary_items.push(entry.clone());
                }
            }
        }
        for item in &items {
            if item["updatedAt"] == at {
                let id = format!(
                    "{}#{}",
                    item["repository"]
                        .as_str()
                        .unwrap_or_default()
                        .to_lowercase(),
                    item["number"]
                );
                if identities.insert(id) {
                    boundary_items
                        .push(json!({"repository":item["repository"],"number":item["number"]}));
                }
            }
        }
        if boundary_items.len() > 128 {
            return Err(ForgeError::PayloadTooLarge);
        }
        result["nextCursor"] = json!({"updatedBefore":at,"seenAt":boundary_items,"scopeHash":hash});
    }
    Ok(result)
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
