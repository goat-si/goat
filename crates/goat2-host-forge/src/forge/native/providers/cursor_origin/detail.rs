//! Cursor Origin detailed change request reads.

use super::super::v1_bridge::{Call, ClientPool, FailureReason, V1Error, V1Result};
use super::{diff, model, paths, reads, transport};
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};

/// `OriginPullRequestProvider.ts:339`: secondary reads may be absent, but authentication and
/// rate limits must still reach the caller.
fn recover<T>(result: V1Result<T>, fallback: T) -> V1Result<T> {
    match result {
        Ok(value) => Ok(value),
        Err(V1Error::Provider(failure))
            if !matches!(
                failure.reason,
                FailureReason::RateLimited | FailureReason::Unauthenticated
            ) =>
        {
            Ok(fallback)
        }
        Err(error) => Err(error),
    }
}

/// `originPullRequests.ts:317`: map a check run and derive the aggregate status.
fn checks(runs: Vec<model::Check>, truncated: bool) -> (Vec<Value>, Value) {
    let mut aggregate: Option<&str> = None;
    let values = runs.into_iter().map(|run| {
        let status = if run.status.as_deref() != Some("completed") {
            if run.status.as_deref() == Some("failing") { "failure" } else { "pending" }
        } else {
            match run.conclusion.as_deref() {
                Some("success") => "success", Some("skipped") => "skipped",
                Some("neutral" | "stale") => "neutral", Some("cancelled") => "cancelled",
                Some("action_required") => "action-required", _ => "failure",
            }
        };
        aggregate = match (aggregate, status) {
            (_, "failure" | "cancelled" | "action-required") => Some("failing"),
            (Some("failing"), _) => Some("failing"),
            (_, "pending") | (Some("pending"), _) => Some("pending"),
            _ => Some("passing"),
        };
        json!({"name":run.name,"status":status,"description":run.output.and_then(|o| o.title),"url":run.details_url})
    }).collect();
    if truncated && aggregate == Some("passing") {
        aggregate = Some("pending");
    }
    (values, json!(aggregate))
}

/// `OriginPullRequestProvider.ts:284`: compare the prepared merge with the current base tip.
async fn mergeability(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    pull: &model::Pull,
) -> V1Result<&'static str> {
    let Some(head) = pull.head.sha.as_deref().filter(|s| !s.is_empty()) else {
        return Ok("unknown");
    };
    if model::state(pull) != "open" {
        return Ok("unknown");
    }
    let ref_path = format!(
        "{}/git/ref/{}",
        paths::repository(&call.repository),
        paths::encode(&format!("heads/{}", pull.base.r#ref))
    );
    let tip: Option<model::RefObject> = recover(
        transport::api(pool, call, ForgeMethod::Get, &ref_path, None)
            .await
            .map(Some),
        None,
    )?;
    let Some(tip) = tip.and_then(|r| r.object).and_then(|o| o.sha) else {
        return Ok("unknown");
    };
    let version = pull.version.as_ref();
    let base = version
        .and_then(|v| v.potential_merge_commit.as_ref())
        .and_then(|m| m.base_sha.as_ref())
        .or_else(|| version.and_then(|v| v.base_sha.as_ref()));
    if base == Some(&tip) {
        if version.and_then(|v| v.head_sha.as_deref()) != Some(head) {
            return Ok("unknown");
        }
        return Ok(
            match version
                .and_then(|v| v.potential_merge_commit.as_ref())
                .and_then(|m| m.state.as_deref())
            {
                Some("prepared") => "mergeable",
                Some("merge_conflict") => "conflicting",
                _ => "unknown",
            },
        );
    }
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("expectedHeadSha", head)
        .finish();
    let path = format!(
        "{}?{query}",
        paths::pull(&call.repository, number, "/mergeability")
    );
    let answer: Option<model::Mergeability> = recover(
        transport::api(pool, call, ForgeMethod::Get, &path, None)
            .await
            .map(Some),
        None,
    )?;
    Ok(match answer {
        Some(a)
            if a.head_sha
                .as_deref()
                .is_some_and(|s| !s.is_empty() && s != head) =>
        {
            "unknown"
        }
        Some(a)
            if a.blockers.as_ref().is_some_and(|b| {
                b.iter()
                    .any(|b| b.kind.as_deref() == Some("merge_conflict"))
            }) =>
        {
            "conflicting"
        }
        Some(a) if a.verdict.as_deref() == Some("mergeable") => "mergeable",
        _ => "unknown",
    })
}

/// `OriginPullRequestProvider.ts:401`: enrich the pull with checks, mergeability and settings.
pub(super) async fn detail(pool: &ClientPool, call: &Call, number: u32) -> V1Result<Value> {
    // The v1 provider reads the pull and the repository at once, then checks and mergeability
    // after the pull (Effect.all): their requests leave in this order, one at a time here.
    let pull = reads::pull(pool, call, number).await?;
    let repository = recover(
        transport::api::<model::Repository>(
            pool,
            call,
            ForgeMethod::Get,
            &paths::repository(&call.repository),
            None,
        )
        .await
        .map(Some),
        None,
    )?;
    let (runs, truncated) = if let Some(head) = pull.head.sha.as_deref().filter(|s| !s.is_empty()) {
        let path = format!(
            "{}/commits/{}/check-runs",
            paths::repository(&call.repository),
            paths::encode(head)
        );
        recover(
            diff::pages::<model::Check>(pool, call, &path, "checkRuns").await,
            (Vec::new(), false),
        )?
    } else {
        (Vec::new(), false)
    };
    let mergeability = mergeability(pool, call, number, &pull).await?;
    let (checks, checks_state) = checks(runs, truncated);
    let mut result = model::change_request(&pull);
    if let Some(object) = result.as_object_mut() {
        object.insert("mergeability".into(), json!(mergeability));
        object.insert("checksState".into(), checks_state);
        object.insert("headSha".into(), json!(pull.head.sha));
        object.insert("body".into(), json!(pull.body.as_deref().unwrap_or("")));
        object.insert(
            "changedFiles".into(),
            pull.changed_files
                .as_ref()
                .map(model::Int64::value)
                .unwrap_or_else(|| json!(0)),
        );
        object.insert("reviewers".into(), json!([]));
        object.insert("checks".into(), json!(checks));
        object.insert("mergeCapabilities".into(), json!({"merge":repository.as_ref().and_then(|r| r.allow_merge_commit).unwrap_or(true),"squash":repository.as_ref().and_then(|r| r.allow_squash_merge).unwrap_or(true),"rebase":false}));
        object.insert("viewerPermissions".into(), json!({"actions":["merge","ready","draft","close","reopen"],"comment":true,"resolve":true,"verdicts":["comment","approve","request-changes"],"requestReviewers":false}));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::super::v1_bridge::Clock;
    use super::*;
    use crate::forge::native::{
        ForgeHttpConfig,
        replay::{Exchange, ReplayServer},
    };
    use crate::secrets::SecretValue;

    #[tokio::test]
    async fn detail_matches_recorded_simple_pull() {
        let server = ReplayServer::start(vec![
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7", 200).expect_header("authorization", "Bearer test-token").json(json!({"number":7,"title":"Change","state":"open","body":"Body","webUrl":"https://cursor.com/codebase/acme/web/pull/7","head":{"ref":"feature","sha":null},"base":{"ref":"main","sha":"base"},"author":{"user":{"handle":"alice"}},"updatedAt":"2026-01-01T00:00:00Z"})),
            Exchange::new("GET", "/v1/origin/repos/acme/web", 200).expect_header("authorization", "Bearer test-token").json(json!({"name":"web"})),
        ], "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            host: "origin.cursor.com".into(),
            repository: "acme/web".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let value = detail(&pool, &call, 7).await.unwrap();
        assert_eq!(value["mergeability"], "unknown");
        assert_eq!(value["checksState"], Value::Null);
        assert_eq!(value["body"], "Body");
        assert_eq!(
            value["mergeCapabilities"],
            json!({"merge":true,"squash":true,"rebase":false})
        );
        assert_eq!(
            value["author"],
            json!({"login":"alice","name":null,"avatarUrl":null})
        );
        server.finish().unwrap();
    }

    #[test]
    fn check_rollup_preserves_failure_and_truncation() {
        let input: Vec<model::Check> = serde_json::from_value(
            json!([{ "name":"a", "status":"completed", "conclusion":"success" }]),
        )
        .unwrap();
        assert_eq!(checks(input, true).1, json!("pending"));
        let input: Vec<model::Check> = serde_json::from_value(json!([{ "name":"a", "status":"completed", "conclusion":"failure" }, { "name":"b", "status":"queued" }])).unwrap();
        assert_eq!(checks(input, true).1, json!("failing"));
    }
    #[tokio::test]
    async fn detail_uses_checks_and_prepared_merge_against_base_tip() {
        let server = ReplayServer::start(vec![
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7", 200).json(json!({"number":7,"title":"Change","state":"open","webUrl":"https://cursor.com/codebase/acme/web/pull/7","head":{"ref":"feature","sha":"head"},"base":{"ref":"main"},"version":{"headSha":"head","potentialMergeCommit":{"baseSha":"base","state":"prepared"}}})),
            Exchange::new("GET", "/v1/origin/repos/acme/web", 200).json(json!({"name":"web","allowMergeCommit":false})),
            Exchange::new("GET", "/v1/origin/repos/acme/web/commits/head/check-runs?pageSize=100", 200).json(json!({"checkRuns":[{"name":"test","status":"completed","conclusion":"success"}]})),
            Exchange::new("GET", "/v1/origin/repos/acme/web/git/ref/heads%2Fmain", 200).json(json!({"object":{"sha":"base"}})),
        ], "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            host: "origin.cursor.com".into(),
            repository: "acme/web".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let value = detail(&pool, &call, 7).await.unwrap();
        assert_eq!(value["mergeability"], "mergeable");
        assert_eq!(value["checksState"], "passing");
        assert_eq!(value["checks"][0]["status"], "success");
        assert_eq!(value["mergeCapabilities"]["merge"], false);
        server.finish().unwrap();
    }

    /// Detail reads the pull, then the repository, one request at a time (see the activity test).
    #[tokio::test]
    async fn detail_sends_one_request_at_a_time_in_recorded_order() {
        use super::super::super::v1_bridge::Clock;
        use crate::forge::native::{
            ForgeHttpConfig,
            replay::{Exchange, ReplayServer},
        };
        use crate::secrets::SecretValue;
        use std::sync::Arc;
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7", 200)
                    .json(serde_json::json!({"number":7,"title":"Change",
                        "webUrl":"https://cursor.com/codebase/acme/web/pull/7",
                        "head":{"ref":"feature"},"base":{"ref":"main"}}))
                    .gate(gate.clone()),
                Exchange::new("GET", "/v1/origin/repos/acme/web", 200)
                    .json(serde_json::json!({"name":"web","allowMergeCommit":true})),
            ],
            "test-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            host: "origin.cursor.com".into(),
            repository: "acme/web".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let held = async {
            server.arrived(1).await;
            // Only a regression could send more in this window; the fixed code cannot.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let sent = server.received().len();
            gate.add_permits(1);
            sent
        };
        let (read, sent) = tokio::join!(detail(&pool, &call, 7), held);
        assert_eq!(sent, 1, "a request left before the first answer arrived");
        read.unwrap();
        server.finish().unwrap();
    }
}
