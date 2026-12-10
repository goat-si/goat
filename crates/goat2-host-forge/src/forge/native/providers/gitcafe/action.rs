//! GitCafe pull and stack actions.

use super::{http, mapping, read};
use crate::forge::native::{
    ForgeMethod,
    providers::v1_bridge::{Call, ClientPool, V1Result},
};
use serde_json::{Map, Value, json};

/// `readStack`, GitCafePullRequestProvider.ts:499-524.
async fn stack(pool: &ClientPool, call: &Call, number: u32) -> V1Result<Value> {
    let envelope = read::read::<super::json::GitCafeStackEnvelope>(
        pool,
        call,
        &format!("{}/stack", read::pull_path(call, number)?),
    )
    .await?;
    let mut stack = envelope["stack"].clone();
    if stack.is_null() {
        return Ok(stack);
    }
    let members = stack["members"].as_array_mut().ok_or_else(read::failed)?;
    for member in members {
        if member["state"] == "merged" {
            continue;
        }
        let n = member["pullRequestNumber"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(read::failed)?;
        let pull = read::pull(pool, call, n).await?;
        if !pull["headOid"].is_null() {
            member["headOid"] = pull["headOid"].clone();
        }
    }
    Ok(stack)
}

/// `runStackAction` and `stackHeadsCurrent`, GitCafePullRequestProvider.ts:179-203,595-633.
async fn stack_action(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    input: &Map<String, Value>,
    action: &str,
    request_id: &(dyn Fn() -> String + Send + Sync),
) -> V1Result<()> {
    let land = action == "merge";
    if !land && action != "update-branch" {
        return Err(read::failed());
    }
    let stack = stack(pool, call, number).await?;
    if stack.is_null()
        || stack["number"] != input.get("stackNumber").cloned().unwrap_or(Value::Null)
    {
        return Err(read::failed());
    }
    let expected = input
        .get("expectedStackHeads")
        .and_then(Value::as_array)
        .ok_or_else(read::failed)?;
    let mut members = stack["members"]
        .as_array()
        .ok_or_else(read::failed)?
        .clone();
    members.sort_by_key(|m| m["position"].as_u64());
    let index = members
        .iter()
        .position(|m| m["pullRequestNumber"].as_u64() == Some(number as u64))
        .ok_or_else(read::failed)?;
    let moved: Vec<_> = members
        .iter()
        .take(if land { index + 1 } else { members.len() })
        .filter(|m| m["state"] != "merged")
        .collect();
    if moved.len() != expected.len()
        || !moved.iter().all(|m| {
            m["headOid"].as_str().is_some_and(|head| {
                expected
                    .iter()
                    .any(|e| e["number"] == m["pullRequestNumber"] && e["headSha"] == head)
            })
        })
    {
        return Err(read::failed());
    }
    let base =
        super::admission::repository_path(&call.host, &call.repository).ok_or_else(read::failed)?;
    let stack_number = stack["number"].as_u64().ok_or_else(read::failed)?;
    let mut body = json!({"expectedRevision":stack["revision"],"requestId":request_id()});
    if land {
        body["throughPullRequestNumber"] = json!(number);
        body["strategy"] = input.get("mergeMethod").cloned().unwrap_or(json!("merge"));
    }
    let response = http::request(
        pool,
        call,
        ForgeMethod::Post,
        &format!(
            "{base}/pulls/stacks/{stack_number}/{}",
            if land { "land-through" } else { "restack" }
        ),
        Some(body),
    )
    .await?;
    if !response["id"].is_string()
        || !response["state"].is_string()
        || matches!(
            response["state"].as_str(),
            Some("failed" | "stopped" | "cancelled" | "reconciliation_required")
        )
    {
        return Err(read::failed());
    }
    Ok(())
}

/// `merge`, GitCafePullRequestProvider.ts:704-748.
async fn merge(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    input: &Map<String, Value>,
    request_id: &(dyn Fn() -> String + Send + Sync),
) -> V1Result<()> {
    let pull = read::pull(pool, call, number).await?;
    if pull["state"] == "merged" {
        return Ok(());
    }
    if pull["mergeRoute"] == "unsupported" {
        return Err(read::failed());
    }
    let base =
        super::admission::repository_path(&call.host, &call.repository).ok_or_else(read::failed)?;
    let base_oid = if pull["mergeRoute"] == "provider" {
        pull["observedBaseOid"].as_str().map(str::to_owned)
    } else {
        let branch = pull["targetBranch"].as_str().ok_or_else(read::failed)?;
        let encoded: String =
            url::form_urlencoded::byte_serialize(format!("refs/heads/{branch}").as_bytes())
                .collect();
        let result = http::request(
            pool,
            call,
            ForgeMethod::Get,
            &format!("{base}/commit?ref={encoded}"),
            None,
        )
        .await?;
        result["oid"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    }
    .ok_or_else(read::failed)?;
    let head = pull["headOid"].as_str().ok_or_else(read::failed)?;
    let response=http::request(pool,call,ForgeMethod::Post,&format!("{}/merge",read::pull_path(call,number)?),Some(json!({"requestId":request_id(),"expectedVersion":pull["version"],"headOid":input.get("headSha").and_then(Value::as_str).unwrap_or(head),"baseOid":base_oid,"strategy":input.get("mergeMethod").cloned().unwrap_or(json!("merge"))}))).await?;
    if !response["id"].is_string()
        || !matches!(response["state"].as_str(), Some("accepted" | "completed"))
        || response.get("reason").is_some_and(|v| !v.is_string())
    {
        return Err(read::failed());
    }
    Ok(())
}

/// `runAction`, GitCafePullRequestProvider.ts:1087-1106.
pub(super) async fn run(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    input: &Map<String, Value>,
    request_id: &(dyn Fn() -> String + Send + Sync),
) -> V1Result<Option<Value>> {
    let action = input
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(read::failed)?;
    if input.contains_key("stackNumber") {
        stack_action(pool, call, number, input, action, request_id).await?;
        return Ok(None);
    }
    if action == "merge" {
        merge(pool, call, number, input, request_id).await?;
        return Ok(None);
    }
    if !matches!(action, "ready" | "draft" | "close" | "reopen") {
        return Err(read::failed());
    }
    let pull = read::pull(pool, call, number).await?;
    let raw = http::request_raw(
        pool,
        call,
        ForgeMethod::Post,
        &format!("{}/{action}", read::pull_path(call, number)?),
        Some(json!({"expectedVersion":pull["version"]})),
    )
    .await?;
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return Ok(None);
    };
    if serde_json::from_value::<super::json::GitCafePull>(value.clone()).is_err() {
        return Ok(None);
    }
    let Ok(mut summary) = mapping::to_change_request(&value, &call.repository, &call.host) else {
        return Ok(None);
    };
    let Some(object) = summary.as_object_mut() else {
        return Ok(None);
    };
    object.remove("additions");
    object.remove("deletions");
    object.remove("mergeability");
    if !value["headOid"].is_null() {
        object.insert("headSha".into(), value["headOid"].clone());
    }
    for key in ["closedAt", "mergedAt"] {
        if let Some(date) = value.get(key) {
            if !date.is_null() && !date.is_string() {
                return Ok(None);
            }
            object.insert(key.into(), date.clone());
        }
    }
    Ok(Some(summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::{
        ForgeHttpConfig,
        providers::v1_bridge::Clock,
        replay::{Exchange, ReplayServer},
    };
    use crate::secrets::SecretValue;
    #[tokio::test]
    async fn close_is_version_fenced_and_returns_left_summary() {
        let pull = json!({"id":"p","number":3,"title":"Title","state":"open","draft":false,"sourceBranch":"branch","targetBranch":"main","headOid":null,"author":{"kind":"local","actorId":"a","handle":"author","displayName":null,"avatarUrl":null},"createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z","version":1,"description":null,"closedAt":null,"mergedAt":null,"sourceRepo":null,"capabilities":{"comment":true,"review":true,"merge":true,"edit":true,"moderate":false}});
        let mut closed = pull.clone();
        closed["state"] = json!("closed");
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/repos/a/b/pulls/3", 200).json(pull),
                Exchange::new("POST", "/api/repos/a/b/pulls/3/close", 200)
                    .expect_json(json!({"expectedVersion":1}))
                    .json(closed),
            ],
            "test-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let call = Call {
            cwd: String::new(),
            host: "git.cafe".into(),
            repository: "a/b".into(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let input = json!({"action":"close"});
        let result = run(&pool, &call, 3, input.as_object().unwrap(), &|| "id".into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result["state"], "closed");
        assert!(result.get("additions").is_none());
        server.finish().unwrap();
    }
}
