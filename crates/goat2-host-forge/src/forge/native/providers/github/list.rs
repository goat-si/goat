//! Repository-scoped pull-request listing.
use super::{
    identity::routing_identity,
    transport::{Ctx, GhError, Graphql, iso_millis},
};
use crate::forge::ForgeError;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
#[path = "list_delta.rs"]
mod delta;
#[path = "list_rows.rs"]
pub(super) mod rows;
#[path = "list_stack_docs.rs"]
mod stack_docs;

fn str_field<'a>(p: &'a Value, key: &str) -> Result<&'a str, ForgeError> {
    p.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::Transport)
}
fn scope_hash(p: &Value) -> Result<String, ForgeError> {
    let mut data = vec![
        p["scopeId"].clone(),
        json!(p["query"].as_str().unwrap_or("").trim()),
        p["state"].clone(),
        p["involvement"].clone(),
    ];
    if ["author", "draft", "review", "checks", "labels"]
        .iter()
        .any(|k| p.get(*k).is_some())
    {
        data.extend([p["author"].clone(), p["draft"].clone()]);
    }
    if ["review", "checks", "labels"]
        .iter()
        .any(|k| p.get(*k).is_some())
    {
        data.extend([
            p["review"].clone(),
            p["checks"].clone(),
            p["labels"].clone(),
        ]);
    }
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&data).map_err(|_| ForgeError::Transport)?)
    ))
}
fn list_query(p: &Value, viewer: &str, repo: &str) -> String {
    let mut q = vec!["is:pr".to_owned()];
    match p["state"].as_str() {
        Some("open") => q.push("is:open".into()),
        Some("closed") => q.extend(["is:closed".into(), "is:unmerged".into()]),
        Some("merged") => q.push("is:merged".into()),
        _ => {}
    }
    match p["involvement"].as_str() {
        Some("authored") => q.push(format!("author:{viewer}")),
        Some("reviewing") => q.push(format!("review-requested:{viewer}")),
        Some("assigned") => q.push("assignee:@me".into()),
        Some("mentions") => q.push("mentions:@me".into()),
        _ => {}
    }
    if let Some(s) = p["query"].as_str().filter(|s| !s.trim().is_empty()) {
        q.push(format!(
            "\"{}\"",
            s.trim().replace('\\', "\\\\").replace('"', "\\\"")
        ));
    }
    if let Some(s) = p.pointer("/cursor/updatedBefore").and_then(Value::as_str) {
        q.push(format!("updated:<={s}"));
    }
    if let Some(labels) = p["labels"].as_array() {
        for l in labels {
            if let Some(s) = l.as_str() {
                q.push(format!("label:\"{}\"", s.trim().replace('"', "")));
            }
        }
    }
    if let Some(s) = p["author"].as_str() {
        q.push(format!(
            "author:\"{}\"",
            if s == "@me" { viewer } else { s }
        ));
    }
    if let Some(b) = p["draft"].as_bool() {
        q.push(format!("draft:{b}"));
    }
    if let Some(s) = p["review"].as_str() {
        q.push(format!(
            "review:{}",
            match s {
                "changes-requested" => "changes_requested",
                "review-required" => "required",
                other => other,
            }
        ));
    }
    if let Some(s) = p["checks"].as_str() {
        q.push(format!(
            "status:{}",
            match s {
                "passing" => "success",
                "failing" => "failure",
                other => other,
            }
        ));
    }
    q.push("sort:updated-desc".into());
    q.push(format!("repo:{repo}"));
    q.join(" ")
}
fn valid_repo(repo: &str) -> bool {
    let parts: Vec<_> = repo.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}
fn fallback_matches(row: &Value, p: &Value, viewer: &str) -> bool {
    let state = match (
        row["mergedAt"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()),
        row["state"].as_str(),
    ) {
        (true, _) | (_, Some("MERGED")) => "merged",
        (_, Some("CLOSED")) => "closed",
        _ => "open",
    };
    if p["state"] != "all" && p["state"] != state {
        return false;
    }
    match p["involvement"].as_str() {
        Some("all") => true,
        Some("authored") => row
            .pointer("/author/login")
            .and_then(Value::as_str)
            .is_some_and(|s| s.eq_ignore_ascii_case(viewer)),
        Some("reviewing") => row
            .pointer("/reviewRequests/nodes")
            .and_then(Value::as_array)
            .is_some_and(|v| {
                v.iter().any(|r| {
                    r.pointer("/requestedReviewer/slug")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty())
                        || r.pointer("/requestedReviewer/login")
                            .and_then(Value::as_str)
                            .is_some_and(|s| s.eq_ignore_ascii_case(viewer))
                })
            }),
        _ => false,
    }
}
async fn enrich_stacks(cx: &Ctx, repository: &str, items: &[Value]) -> Result<(), ForgeError> {
    let Some((owner, name)) = repository.split_once('/') else {
        return Err(ForgeError::Transport);
    };
    // v1 batches up to 25 concurrent requests; the summary DTO does not expose stack data.
    for chunk in items.chunks(25) {
        let mut variables = serde_json::Map::new();
        for (i, row) in chunk.iter().enumerate() {
            variables.insert(format!("_{i}_owner"), json!(owner));
            variables.insert(format!("_{i}_name"), json!(name));
            variables.insert(format!("_{i}_number"), row["number"].clone());
        }
        let result = cx
            .graphql(Graphql::new(
                "listPullRequestStackMemberships",
                stack_docs::STACK_DOCS[chunk.len() - 1],
                "PullRequestStackMembership",
                Value::Object(variables),
            ))
            .await;
        if let Err(error) = result
            && let Some(fence) = error.fence()
        {
            return Err(fence);
        }
    }
    Ok(())
}

pub(crate) async fn rpc_list(cx: &Ctx, p: &Value) -> Result<Value, ForgeError> {
    let obj = p.as_object().ok_or(ForgeError::Transport)?;
    if obj.keys().any(|k| {
        ![
            "cwd",
            "host",
            "repository",
            "scopeId",
            "query",
            "author",
            "draft",
            "review",
            "checks",
            "labels",
            "state",
            "involvement",
            "limit",
            "cursor",
            "refresh",
        ]
        .contains(&k.as_str())
    }) {
        return Err(ForgeError::Transport);
    }
    let _ = str_field(p, "cwd")?;
    let host = str_field(p, "host")?;
    let repo = str_field(p, "repository")?;
    let scope = str_field(p, "scopeId")?;
    if !rows::metadata(host)
        || !rows::metadata(repo)
        || !rows::metadata(scope)
        || !valid_repo(repo)
        || !host.eq_ignore_ascii_case(&cx.host)
    {
        return Err(ForgeError::Transport);
    }
    let state = str_field(p, "state")?;
    let involvement = str_field(p, "involvement")?;
    if !["all", "open", "closed", "merged"].contains(&state)
        || !["all", "reviewing", "authored", "assigned", "mentions"].contains(&involvement)
    {
        return Err(ForgeError::Transport);
    }
    let limit = p["limit"]
        .as_u64()
        .filter(|n| (1..=50).contains(n))
        .ok_or(ForgeError::Transport)? as usize;
    if let Some(s) = p.get("query") {
        let s = s.as_str().ok_or(ForgeError::Transport)?;
        if s.trim() != s || s.encode_utf16().count() > 200 {
            return Err(ForgeError::Transport);
        }
    }
    if let Some(a) = p.get("author") {
        let s = a.as_str().ok_or(ForgeError::Transport)?;
        if s.is_empty()
            || s.len() > 39
            || s.starts_with('-')
            || s.ends_with('-')
            || s.contains("--")
            || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(ForgeError::Transport);
        }
    }
    if ["draft", "refresh"]
        .iter()
        .any(|k| p.get(*k).is_some_and(|v| !v.is_boolean()))
        || p.get("review").is_some_and(|v| {
            !v.as_str().is_some_and(|s| {
                ["approved", "changes-requested", "review-required", "none"].contains(&s)
            })
        })
        || p.get("checks").is_some_and(|v| {
            !v.as_str()
                .is_some_and(|s| ["passing", "failing", "pending"].contains(&s))
        })
    {
        return Err(ForgeError::Transport);
    }
    if let Some(labels) = p.get("labels") {
        let arr = labels
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 10)
            .ok_or(ForgeError::Transport)?;
        if arr.iter().any(|v| {
            !v.as_str().is_some_and(|s| {
                !s.is_empty()
                    && s.trim() == s
                    && s.encode_utf16().count() <= 100
                    && !s.chars().any(|c| {
                        c.is_control() || matches!(c, '"' | '\\' | '\u{2028}' | '\u{2029}')
                    })
            })
        }) {
            return Err(ForgeError::Transport);
        }
    }
    let hash = scope_hash(p)?;
    let cursor = p.get("cursor");
    let mut seen = HashSet::new();
    if let Some(c) = cursor {
        let obj = c.as_object().ok_or(ForgeError::Transport)?;
        if obj.keys().any(|k| {
            ![
                "updatedBefore",
                "delivered",
                "seenAt",
                "resumeAfter",
                "scopeHash",
            ]
            .contains(&k.as_str())
        }) || c["scopeHash"] != hash
            || !c["updatedBefore"]
                .as_str()
                .is_some_and(goat2_contracts::serde_util::is_rfc3339)
            || c["delivered"].as_u64().is_none_or(|n| n > u32::MAX as u64)
        {
            return Err(ForgeError::Transport);
        }
        if let Some(a) = c.get("seenAt") {
            let a = a
                .as_array()
                .filter(|a| a.len() <= 128)
                .ok_or(ForgeError::Transport)?;
            for n in a {
                seen.insert(
                    n.as_u64()
                        .filter(|n| *n > 0 && *n <= u32::MAX as u64)
                        .ok_or(ForgeError::Transport)?,
                );
            }
        }
        if c.get("resumeAfter")
            .is_some_and(|v| !v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 4096))
        {
            return Err(ForgeError::Transport);
        }
    }
    let viewer = routing_identity(cx, true)
        .await
        .map_err(|e| rows::failure(&e))?
        .viewer;
    let q = list_query(p, &viewer, repo);
    let listing_serves = !matches!(involvement, "assigned" | "mentions")
        && cursor.is_none()
        && p["query"].as_str().unwrap_or("").trim().is_empty()
        && ["author", "draft", "review", "checks", "labels"]
            .iter()
            .all(|k| p.get(*k).is_none());
    let refresh = p["refresh"].as_bool().unwrap_or(false);
    let response = delta::search(cx, repo, &q, limit + 1 + seen.len(), refresh).await;
    let mut continues = true;
    let mut full = true;
    let mut served_from = None;
    let mut page = match response {
        Ok(listing) if !listing.page.rows.is_empty() || !listing_serves => {
            full = listing.full;
            served_from = listing.served_from;
            listing.page
        }
        Ok(_) => {
            continues = false;
            rows::fallback_pages(cx, repo, state, limit + 1)
                .await
                .map_err(|e| rows::failure(&e))?
        }
        Err(GhError::Failed {
            status: 500..=599, ..
        }) if listing_serves => {
            continues = false;
            rows::fallback_pages(cx, repo, state, limit + 1)
                .await
                .map_err(|e| rows::failure(&e))?
        }
        Err(e) => return Err(rows::failure(&e)),
    };
    let mut requested = limit + 1;
    if !continues {
        loop {
            let count = page
                .rows
                .iter()
                .filter(|r| fallback_matches(r, p, &viewer))
                .count();
            if count >= limit || page.raw_count < requested || requested >= 1000 {
                break;
            }
            requested = (requested * 2).min(1000);
            page = rows::fallback_pages(cx, repo, state, requested)
                .await
                .map_err(|e| rows::failure(&e))?;
        }
    }
    let valid_count = page.rows.len();
    let mut matching: Vec<Value> = page
        .rows
        .into_iter()
        .filter(|row| {
            if continues {
                !(row["updatedAt"]
                    == p.pointer("/cursor/updatedBefore")
                        .cloned()
                        .unwrap_or(Value::Null)
                    && row["number"].as_u64().is_some_and(|n| seen.contains(&n)))
            } else {
                fallback_matches(row, p, &viewer)
            }
        })
        .collect();
    let truncated = if continues {
        page.truncated
            || page
                .raw_count
                .saturating_sub(valid_count.saturating_sub(matching.len()))
                > limit
    } else {
        page.truncated || matching.len() > limit || page.raw_count >= requested
    };
    matching.truncate(limit);
    // The answer names no stack, so a repeated read does not pay for this lookup again.
    if full && cx.host.eq_ignore_ascii_case("github.com") && !matching.is_empty() {
        enrich_stacks(cx, repo, &matching).await?;
    }
    let mut fetched = Vec::new();
    for row in matching {
        let mut summary = rows::summary(cx, repo, &row)?;
        if let Some(read) = served_from {
            summary["syncedAt"] = json!(iso_millis(read));
        }
        fetched.push(summary);
    }
    let mut delivered = HashSet::new();
    let items: Vec<Value> = fetched
        .iter()
        .filter(|r| {
            !(r["updatedAt"]
                == p.pointer("/cursor/updatedBefore")
                    .cloned()
                    .unwrap_or(Value::Null)
                && r["number"].as_u64().is_some_and(|n| seen.contains(&n)))
                && delivered.insert(r["number"].as_u64())
        })
        .cloned()
        .collect();
    let mut result = json!({"scopeId":scope,"host":host,"repository":repo,"items":items,"truncated":truncated,"continues":continues});
    let fields: Vec<_> = ["review", "checks", "labels"]
        .into_iter()
        .filter(|k| p.get(*k).is_some())
        .collect();
    if !fields.is_empty() {
        result["serverFilteredFields"] = json!(fields);
    }
    if continues && truncated && !fetched.is_empty() {
        let boundary = fetched
            .iter()
            .filter_map(|r| r["updatedAt"].as_str())
            .min()
            .ok_or(ForgeError::PayloadTooLarge)?;
        let mut nums = Vec::new();
        let mut unique = HashSet::new();
        if cursor.is_some_and(|c| c["updatedBefore"] == boundary) {
            for n in cursor
                .and_then(|c| c["seenAt"].as_array())
                .into_iter()
                .flatten()
            {
                if unique.insert(n.as_u64()) {
                    nums.push(n.clone());
                }
            }
        }
        for row in &fetched {
            if row["updatedAt"] == boundary && unique.insert(row["number"].as_u64()) {
                nums.push(row["number"].clone());
            }
        }
        if nums.len() > 128 {
            return Err(ForgeError::PayloadTooLarge);
        }
        let delivered_count =
            cursor.and_then(|c| c["delivered"].as_u64()).unwrap_or(0) + items.len() as u64;
        result["nextCursor"] = json!({"updatedBefore":boundary,"delivered":delivered_count,"seenAt":nums,"scopeHash":hash});
    }
    Ok(result)
}
#[cfg(test)]
#[path = "list_tests.rs"]
mod tests;
