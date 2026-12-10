use super::*;
use std::collections::HashSet;

pub(super) async fn review(
    cx: &Ctx,
    target: &Target<'_>,
    input: &Map<String, Value>,
) -> Result<(), ForgeError> {
    let id = input
        .get("runId")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
        .ok_or(ForgeError::WritePrecondition)?;
    let ids = input
        .get("environmentIds")
        .and_then(Value::as_array)
        .ok_or(ForgeError::WritePrecondition)?;
    let unique: HashSet<_> = ids
        .iter()
        .filter_map(Value::as_u64)
        .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
        .collect();
    if !target.valid_sha(false) || ids.is_empty() || ids.len() > 30 || unique.len() != ids.len() {
        return Err(ForgeError::WritePrecondition);
    }
    let path = format!("{}/actions/runs/{id}", target.path()?);
    let fetched = cx
        .rest(Rest::get("readRunForDeploymentReview", &path).max_bytes(256_000))
        .await
        .map_err(|_| ForgeError::WritePrecondition)?;
    let valid = fetched.status == 200
        && !fetched.invalid_utf8()
        && fetched.json().is_some_and(|run| {
            run["id"].as_u64() == Some(id)
                && run["head_sha"].as_str() == Some(target.sha)
                && run["status"] == "waiting"
                && target.repository_matches(&run)
                && target.belongs(&run)
        });
    if !valid {
        return Err(ForgeError::WritePrecondition);
    }
    let reply = cx
        .rest(
            Rest::get(
                "readPendingDeploymentReview",
                format!("{path}/pending_deployments"),
            )
            .max_bytes(256_000),
        )
        .await
        .map_err(|_| ForgeError::WritePrecondition)?;
    let data = if reply.status == 200 && !reply.invalid_utf8() {
        reply.json()
    } else {
        None
    };
    let entries = data
        .as_ref()
        .and_then(Value::as_array)
        .ok_or(ForgeError::WritePrecondition)?;
    if entries.len() > 30 {
        return Err(ForgeError::WritePrecondition);
    }
    let mut seen = HashSet::new();
    for entry in entries {
        let env = &entry["environment"];
        let env_id = env["id"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
            .ok_or(ForgeError::WritePrecondition)?;
        let name = env["name"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.trim() == *s
                    && s.len() <= 256
                    && !s.chars().any(char::is_control)
            })
            .ok_or(ForgeError::WritePrecondition)?;
        let _ = name;
        if !seen.insert(env_id) || !entry["current_user_can_approve"].is_boolean() {
            return Err(ForgeError::WritePrecondition);
        }
    }
    if !unique.iter().all(|id| {
        entries.iter().any(|entry| {
            entry["environment"]["id"].as_u64() == Some(*id)
                && entry["current_user_can_approve"] == true
        })
    }) {
        return Err(ForgeError::WritePrecondition);
    }
    let fresh = core::change_request(cx, target.host, target.repo, target.number)
        .await
        .map_err(|_| ForgeError::WritePrecondition)?;
    if api::verify_pr_url(target.host, target.repo, target.number, &fresh.url).is_err()
        || fresh.head_sha.as_deref() != Some(target.sha)
        || fresh.head_branch != target.branch
        || !fresh
            .head_repository_name_with_owner
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(target.head_repo))
    {
        return Err(ForgeError::WritePrecondition);
    }
    let state = if input.get("action").and_then(Value::as_str) == Some("approve-deployment") {
        "approved"
    } else {
        "rejected"
    };
    let body = json!({"environment_ids":ids,"state":state,"comment":input.get("message").and_then(Value::as_str).unwrap_or("")});
    let reply = cx
        .rest(
            Rest::new(
                "reviewPendingDeployment",
                ForgeMethod::Post,
                format!("{path}/pending_deployments"),
            )
            .body(body),
        )
        .await
        .map_err(|_| ForgeError::Transport)?;
    let valid = reply.status == 200
        && !reply.invalid_utf8()
        && reply
            .json()
            .and_then(|v| v.as_array().cloned())
            .is_some_and(|items| {
                !items.is_empty()
                    && items.len() <= 30
                    && items.iter().all(|v| {
                        v["id"]
                            .as_u64()
                            .is_some_and(|n| n > 0 && n <= 9_007_199_254_740_991)
                            && v["sha"].as_str() == Some(target.sha)
                    })
            });
    if !valid {
        return Err(ForgeError::Transport);
    }
    Ok(())
}
