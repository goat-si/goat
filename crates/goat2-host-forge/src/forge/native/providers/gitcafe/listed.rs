//! GitCafe reviewer and label listings.

use super::{
    http,
    json::{ActorEntry, Label, NonBlank},
    mapping, read,
};
use crate::forge::native::{
    ForgeMethod,
    providers::v1_bridge::{Call, ClientPool, FailureReason, V1Error, V1Result},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Deserialize)]
struct Listed {
    #[allow(dead_code, reason = "decoded to refuse a candidate row without an id")]
    id: NonBlank,
}

fn reviewer_error(error: V1Error) -> V1Error {
    match error {
        V1Error::Provider(f) if f.reason == FailureReason::Forbidden => read::failed(),
        other => other,
    }
}

/// `listReviewerCandidates`, GitCafePullRequestProvider.ts:1179-1206.
pub(super) async fn reviewers(pool: &ClientPool, call: &Call, number: u32) -> V1Result<Value> {
    let path = read::pull_path(call, number)?;
    let pull = read::pull(pool, call, number).await?;
    let candidates = read::pages::<ActorEntry>(pool, call, &format!("{path}/reviewer-candidates"))
        .await
        .map_err(reviewer_error)?;
    let requested = read::pages::<Listed>(pool, call, &format!("{path}/reviewers"))
        .await
        .map_err(reviewer_error)?;
    let ids: HashSet<String> = requested["items"]
        .as_array()
        .ok_or_else(read::failed)?
        .iter()
        .map(|v| v["id"].as_str().map(str::to_owned).ok_or_else(read::failed))
        .collect::<V1Result<_>>()?;
    let author = pull["author"]["actorId"]
        .as_str()
        .ok_or_else(read::failed)?;
    Ok(
        json!({"candidates":mapping::to_reviewer_candidates(&candidates,&ids,author,&call.host).map_err(|_| read::failed())?,"truncated":!candidates["next"].is_null()}),
    )
}

/// `listLabelCandidates`, GitCafePullRequestProvider.ts:1215-1234.
pub(super) async fn labels(pool: &ClientPool, call: &Call, number: u32) -> V1Result<Value> {
    let base =
        super::admission::repository_path(&call.host, &call.repository).ok_or_else(read::failed)?;
    let all = read::pages::<Label>(pool, call, &format!("{base}/labels")).await?;
    let current =
        read::pages::<Listed>(pool, call, &format!("{base}/pulls/{number}/labels")).await?;
    let ids: HashSet<&str> = current["items"]
        .as_array()
        .ok_or_else(read::failed)?
        .iter()
        .filter_map(|v| v["id"].as_str())
        .collect();
    let items = all["items"].as_array().ok_or_else(read::failed)?.iter().map(|label| json!({"name":label["name"],"color":label["color"],"description":label.get("description").unwrap_or(&Value::Null),"isApplied":label["id"].as_str().is_some_and(|id|ids.contains(id))})).collect::<Vec<_>>();
    Ok(json!({"candidates":items,"truncated":!all["next"].is_null()}))
}

/// `toggleListed`, GitCafePullRequestProvider.ts:468-494.
pub(super) async fn toggle(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    list: &str,
    ids: &[String],
    on: bool,
) -> V1Result<()> {
    let key = match list {
        "reviewers" => "actorIds",
        "labels" => "labelIds",
        _ => return Err(read::failed()),
    };
    let path = read::pull_path(call, number)?;
    let pull = read::pull(pool, call, number).await?;
    let version = pull["version"].as_u64().ok_or_else(read::failed)?;
    let current = read::pages::<Listed>(pool, call, &format!("{path}/{list}"))
        .await
        .map_err(|e| {
            if list == "reviewers" {
                reviewer_error(e)
            } else {
                e
            }
        })?;
    let mut values: Vec<String> = current["items"]
        .as_array()
        .ok_or_else(read::failed)?
        .iter()
        .map(|v| v["id"].as_str().map(str::to_owned).ok_or_else(read::failed))
        .collect::<V1Result<_>>()?;
    let len = values.len();
    if on {
        for id in ids {
            if !values.contains(id) {
                values.push(id.clone());
            }
        }
    } else {
        values.retain(|id| !ids.contains(id));
    }
    if len == values.len() {
        return Ok(());
    }
    let response = http::request(
        pool,
        call,
        ForgeMethod::Put,
        &format!("{path}/{list}"),
        Some(json!({"expectedVersion":version,(key):values})),
    )
    .await
    .map_err(|e| {
        if list == "reviewers" {
            reviewer_error(e)
        } else {
            e
        }
    })?;
    response["version"].as_u64().ok_or_else(read::failed)?;
    Ok(())
}

/// `setReviewerRequest`, GitCafePullRequestProvider.ts:1207-1214.
pub(super) async fn set_reviewers(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    input: &serde_json::Map<String, Value>,
) -> V1Result<()> {
    let reviewers = input
        .get("reviewers")
        .and_then(Value::as_array)
        .ok_or_else(read::failed)?;
    let ids = reviewers
        .iter()
        .map(|r| r["id"].as_str().map(str::to_owned).ok_or_else(read::failed))
        .collect::<V1Result<Vec<_>>>()?;
    let requested = input
        .get("requested")
        .and_then(Value::as_bool)
        .ok_or_else(read::failed)?;
    toggle(pool, call, number, "reviewers", &ids, requested)
        .await
        .map_err(reviewer_error)
}

/// `setLabels`, GitCafePullRequestProvider.ts:1261-1275.
pub(super) async fn set_labels(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    input: &serde_json::Map<String, Value>,
) -> V1Result<()> {
    let names = input
        .get("labels")
        .and_then(Value::as_array)
        .ok_or_else(read::failed)?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or_else(read::failed))
        .collect::<V1Result<Vec<_>>>()?;
    let applied = input
        .get("applied")
        .and_then(Value::as_bool)
        .ok_or_else(read::failed)?;
    let base =
        super::admission::repository_path(&call.host, &call.repository).ok_or_else(read::failed)?;
    let labels = read::pages::<Label>(pool, call, &format!("{base}/labels")).await?;
    let selected = labels["items"]
        .as_array()
        .ok_or_else(read::failed)?
        .iter()
        .filter(|label| {
            label["name"]
                .as_str()
                .is_some_and(|name| names.iter().any(|n| n == name))
        })
        .map(|label| {
            label["id"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(read::failed)
        })
        .collect::<V1Result<Vec<_>>>()?;
    if selected.len() != names.len() {
        return Err(read::failed());
    }
    toggle(pool, call, number, "labels", &selected, applied).await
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
    async fn label_candidates_include_applied_state() {
        let server=ReplayServer::start(vec![
            Exchange::new("GET","/api/repos/a/b/labels?limit=100",200).json(json!({"items":[{"id":"x","name":"bug","color":"ff0000","description":null}],"next":null})),
            Exchange::new("GET","/api/repos/a/b/pulls/3/labels?limit=100",200).json(json!({"items":[{"id":"x"}],"next":null})),
        ],"test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let call = Call {
            host: "git.cafe".into(),
            repository: "a/b".into(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        assert_eq!(
            labels(&pool, &call, 3).await.unwrap(),
            json!({"candidates":[{"name":"bug","color":"ff0000","description":null,"isApplied":true}],"truncated":false})
        );
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn toggle_uses_current_ids_and_pull_version() {
        let pull = json!({"id":"p","number":3,"title":"Title","state":"open","draft":false,"sourceBranch":"branch","targetBranch":"main","headOid":null,"author":{"kind":"local","actorId":"a","handle":"author","displayName":null,"avatarUrl":null},"createdAt":"x","updatedAt":"y","version":7,"description":null,"closedAt":null,"mergedAt":null,"sourceRepo":null,"capabilities":{"comment":true,"review":true,"merge":true,"edit":true,"moderate":false}});
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/repos/a/b/pulls/3", 200).json(pull),
                Exchange::new("GET", "/api/repos/a/b/pulls/3/reviewers?limit=100", 200)
                    .json(json!({"items":[{"id":"one"}],"next":null})),
                Exchange::new("PUT", "/api/repos/a/b/pulls/3/reviewers", 200)
                    .expect_json(json!({"expectedVersion":7,"actorIds":["one","two"]}))
                    .json(json!({"version":8})),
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
            host: "git.cafe".into(),
            repository: "a/b".into(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        toggle(&pool, &call, 3, "reviewers", &["two".into()], true)
            .await
            .unwrap();
        server.finish().unwrap();
    }
}
