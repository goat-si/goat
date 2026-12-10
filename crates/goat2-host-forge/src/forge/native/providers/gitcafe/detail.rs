//! GitCafe summary and detail reads.

use super::{
    diff,
    json::{ActorEntry, Check, Label},
    mapping, read,
};
use crate::forge::native::providers::v1_bridge::{
    Call, ClientPool, FailureReason, V1Error, V1Result,
};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

#[derive(Deserialize)]
struct MergeStatus {
    conflicts: String,
    #[serde(rename = "fastForward")]
    fast_forward: Option<bool>,
    strategies: Vec<String>,
    #[serde(default, deserialize_with = "optional")]
    permitted: Option<bool>,
    #[serde(default, deserialize_with = "optional")]
    reasons: Option<Vec<String>>,
    #[serde(default, deserialize_with = "optional")]
    blockers: Option<Vec<Blocker>>,
}
#[derive(Deserialize)]
struct Blocker {
    #[serde(rename = "blockedStrategies")]
    #[serde(default, deserialize_with = "optional")]
    blocked_strategies: Option<Vec<String>>,
}
#[derive(Deserialize)]
struct Counts {
    pending: super::json::NonNegativeInt,
    failing: super::json::NonNegativeInt,
    total: super::json::NonNegativeInt,
}
#[derive(Deserialize)]
struct Status {
    merge: MergeStatus,
    checks: Counts,
}

fn optional<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

fn stats_failure(error: V1Error) -> V1Result<Option<Value>> {
    match error {
        V1Error::Provider(f)
            if !matches!(
                f.reason,
                FailureReason::Unauthenticated | FailureReason::RateLimited
            ) =>
        {
            Ok(None)
        }
        other => Err(other),
    }
}

async fn stats(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    pull: &Value,
) -> V1Result<Option<Value>> {
    if pull["headOid"].is_null() {
        return Ok(None);
    }
    match diff::line_stats(
        pool,
        call,
        number,
        pull["version"].as_u64().ok_or_else(read::failed)?,
    )
    .await
    {
        Ok(v) => Ok(Some(v)),
        Err(e) => stats_failure(e),
    }
}

fn settled(out: &mut Value, pull: &Value) {
    if pull["state"] == "open" && pull.get("providerMerge").is_some_and(|m| !m.is_null()) {
        out["state"] = json!("merged");
        out["mergedAt"] = pull["providerMerge"]["mergedAt"].clone();
    }
}

/// `getChangeRequestSummary`, GitCafePullRequestProvider.ts:871-892.
pub(super) async fn summary(pool: &ClientPool, call: &Call, number: u32) -> V1Result<Value> {
    let pull = read::pull(pool, call, number).await?;
    let changes = stats(pool, call, number, &pull).await?;
    let mut out = mapping::to_change_request(&pull, &call.repository, &call.host)
        .map_err(|_| read::failed())?;
    let object = out.as_object_mut().ok_or_else(read::failed)?;
    object.remove("additions");
    object.remove("deletions");
    if let Some(changes) = changes.and_then(|v| v.as_object().cloned()) {
        object.extend(changes);
    }
    object.insert("closedAt".into(), pull["closedAt"].clone());
    object.insert("mergedAt".into(), pull["mergedAt"].clone());
    settled(&mut out, &pull);
    Ok(out)
}

/// `getChangeRequest`, GitCafePullRequestProvider.ts:893-978.
pub(super) async fn detail(pool: &ClientPool, call: &Call, number: u32) -> V1Result<Value> {
    let pull = read::pull(pool, call, number).await?;
    let path = read::pull_path(call, number)?;
    let raw = read::read::<Status>(pool, call, &format!("{path}/status")).await?;
    if raw["merge"].get("fastForward").is_none() {
        return Err(read::failed());
    }
    let status: Status = serde_json::from_value(raw).map_err(|_| read::failed())?;
    let base =
        super::admission::repository_path(&call.host, &call.repository).ok_or_else(read::failed)?;
    let checks = if let Some(head) = pull["headOid"].as_str() {
        let encoded: String = url::form_urlencoded::byte_serialize(head.as_bytes()).collect();
        Some(read::pages::<Check>(pool, call, &format!("{base}/commits/{encoded}/checks")).await?)
    } else {
        None
    };
    let changes = stats(pool, call, number, &pull).await?;
    let reviewers = match read::pages::<ActorEntry>(pool, call, &format!("{path}/reviewers")).await
    {
        Err(V1Error::Provider(f)) if f.reason == FailureReason::Forbidden => {
            json!({"items":[],"next":null})
        }
        other => other?,
    };
    let labels = read::pages::<Label>(pool, call, &format!("{path}/labels")).await?;
    let mut listed = pull.clone();
    listed["reviewers"] = reviewers["items"].clone();
    listed["labels"] = labels["items"].clone();
    let check_list = match &checks {
        Some(c) => mapping::to_checks(c).map_err(|_| read::failed())?,
        None => json!([]),
    };
    let check_state = if checks.as_ref().is_some_and(|c| c["next"].is_null()) {
        mapping::checks_state_of(&check_list).map_err(|_| read::failed())?
    } else if status.checks.total.0 == 0.0 {
        Value::Null
    } else if status.checks.failing.0 > 0.0 {
        json!("failing")
    } else if status.checks.pending.0 > 0.0 {
        json!("pending")
    } else {
        json!("passing")
    };
    let mut permissions = mapping::to_viewer_permissions(&pull).map_err(|_| read::failed())?;
    let merging = status.merge.reasons.as_ref().is_some_and(|r| {
        r.iter()
            .any(|s| s == "provider-merge-pending" || s == "native-operation-pending")
    });
    if (status.merge.permitted == Some(false) || merging)
        && let Some(actions) = permissions["actions"].as_array_mut()
    {
        actions.retain(|a| a != "merge");
    }
    let strategy = |name: &str| {
        status.merge.permitted != Some(false)
            && status.merge.strategies.iter().any(|s| s == name)
            && !status.merge.blockers.as_ref().is_some_and(|bs| {
                bs.iter().any(|b| {
                    b.blocked_strategies
                        .as_ref()
                        .is_some_and(|v| v.iter().any(|s| s == name))
                })
            })
    };
    let mut out = mapping::to_change_request(&listed, &call.repository, &call.host)
        .map_err(|_| read::failed())?;
    out["autoMergeEnabled"] = json!(merging);
    out["headSha"] = pull["headOid"].clone();
    out["body"] = json!(pull["description"].as_str().unwrap_or(""));
    if !pull["sourceRepo"].is_null() {
        out["headRepositoryNameWithOwner"] = json!(format!(
            "{}/{}",
            pull["sourceRepo"]["owner"]
                .as_str()
                .ok_or_else(read::failed)?,
            pull["sourceRepo"]["name"]
                .as_str()
                .ok_or_else(read::failed)?
        ));
    }
    for key in ["additions", "deletions", "changedFiles"] {
        out[key] = changes
            .as_ref()
            .and_then(|v| v.get(key))
            .cloned()
            .unwrap_or(json!(0));
    }
    out["closedAt"] = pull["closedAt"].clone();
    out["mergedAt"] = pull["mergedAt"].clone();
    settled(&mut out, &pull);
    out["reviewers"] = mapping::to_reviewers(&listed, &call.host).map_err(|_| read::failed())?;
    out["checks"] = check_list;
    if !check_state.is_null() {
        out["checksState"] = check_state;
    }
    out["mergeability"] = json!(match status.merge.conflicts.as_str() {
        "conflicting" => "conflicting",
        "none" => "mergeable",
        _ => "unknown",
    });
    out["baseComparison"] = json!(match status.merge.fast_forward {
        Some(true) => "up-to-date",
        Some(false) => "behind",
        None => "unknown",
    });
    out["mergeCapabilities"] =
        json!({"merge":strategy("merge"),"squash":strategy("squash"),"rebase":strategy("rebase")});
    out["viewerPermissions"] = permissions;
    Ok(out)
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
    async fn summary_and_detail_read_the_requested_pull() {
        let pull = json!({"id":"p","number":3,"title":"Title","state":"open","draft":false,"sourceBranch":"branch","targetBranch":"main","headOid":null,"author":{"kind":"local","actorId":"a","handle":"author","displayName":null,"avatarUrl":null},"createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z","version":1,"description":"body","closedAt":null,"mergedAt":null,"sourceRepo":null,"capabilities":{"comment":true,"review":true,"merge":true,"edit":true,"moderate":false}});
        let empty = json!({"items":[],"next":null});
        let server=ReplayServer::start(vec![
            Exchange::new("GET","/api/repos/a/b/pulls/3",200).json(pull.clone()),
            Exchange::new("GET","/api/repos/a/b/pulls/3",200).json(pull),
            Exchange::new("GET","/api/repos/a/b/pulls/3/status",200).json(json!({"merge":{"conflicts":"none","fastForward":true,"strategies":["merge"]},"checks":{"pending":0,"failing":0,"total":0}})),
            Exchange::new("GET","/api/repos/a/b/pulls/3/reviewers?limit=100",200).json(empty.clone()),
            Exchange::new("GET","/api/repos/a/b/pulls/3/labels?limit=100",200).json(empty),
        ],"test-token").await;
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
        let summary = summary(&pool, &call, 3).await.unwrap();
        assert_eq!(summary["title"], "Title");
        assert!(summary.get("additions").is_none());
        let detail = detail(&pool, &call, 3).await.unwrap();
        assert_eq!(detail["body"], "body");
        assert_eq!(detail["mergeability"], "mergeable");
        assert_eq!(
            detail["mergeCapabilities"],
            json!({"merge":true,"squash":false,"rebase":false})
        );
        server.finish().unwrap();
    }
}
