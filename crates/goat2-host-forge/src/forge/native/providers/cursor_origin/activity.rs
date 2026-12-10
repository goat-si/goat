//! Cursor Origin activity and review-thread mapping.
use super::super::v1_bridge::{Call, ClientPool, FailureReason, V1Error, V1Result};
use super::{diff, model, paths, reads};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// `OriginPullRequestProvider.ts:443`: unread parts are empty and truncated, except auth,
/// rate-limit and not-found errors, which must reach the caller.
async fn part<T: DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    suffix: &str,
    field: &str,
) -> V1Result<(Vec<T>, bool)> {
    match diff::pages(
        pool,
        call,
        &paths::pull(&call.repository, number, suffix),
        field,
    )
    .await
    {
        Ok(value) => Ok(value),
        Err(V1Error::Provider(failure))
            if !matches!(
                failure.reason,
                FailureReason::RateLimited
                    | FailureReason::Unauthenticated
                    | FailureReason::NotFound
            ) =>
        {
            Ok((Vec::new(), true))
        }
        Err(error) => Err(error),
    }
}

fn edited(comment: &model::Comment) -> Option<&str> {
    comment
        .updated_at
        .as_deref()
        .filter(|updated| *updated != comment.created_at)
}

/// `originChangeRequests.ts:45`: group inline comments by their first-seen thread.
fn threads(comments: &[model::Comment], head: Option<&str>) -> Vec<Value> {
    let mut threads: Vec<Value> = Vec::new();
    for comment in comments {
        let Some(thread) = comment
            .thread
            .as_ref()
            .filter(|t| t.path.as_deref().is_some_and(|s| !s.is_empty()))
        else {
            continue;
        };
        let index = threads.iter().position(|t| t["id"] == thread.id).unwrap_or_else(|| {
            let line = thread.end_line.as_ref().or(thread.start_line.as_ref()).filter(|n| n.number() > 0.0).map(model::Int64::value);
            let outdated = head.filter(|s| !s.is_empty()).zip(thread.version.as_ref().and_then(|v| v.head_sha.as_deref()).filter(|s| !s.is_empty())).is_some_and(|(a,b)| a != b);
            threads.push(json!({"id":thread.id,"path":thread.path,"line":line,"side":if thread.side.as_deref()==Some("left") {"left"} else {"right"},"isResolved":thread.resolved_at.as_deref().is_some_and(|s| !s.is_empty()),"isOutdated":outdated,"comments":[]}));
            threads.len()-1
        });
        if let Some(items) = threads[index]["comments"].as_array_mut() {
            items.push(json!({"id":comment.id,"author":model::actor(comment.author.as_ref()),"body":comment.body.as_deref().unwrap_or(""),"createdAt":comment.created_at,"editedAt":edited(comment),"url":null}));
        }
    }
    threads
}

/// `OriginPullRequestProvider.ts:443`: read comments, reviews, commits and head independently.
pub(super) async fn activity(pool: &ClientPool, call: &Call, number: u32) -> V1Result<Value> {
    let pull_read = async {
        match reads::pull(pool, call, number).await {
            Ok(pull) => Ok(Some(pull)),
            Err(V1Error::Provider(failure))
                if !matches!(
                    failure.reason,
                    FailureReason::RateLimited | FailureReason::Unauthenticated
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    };
    let ((comments, comments_truncated), (reviews, reviews_truncated), (commits, _), pull): (
        (Vec<model::Comment>, bool),
        (Vec<model::Review>, bool),
        (Vec<model::Commit>, bool),
        Option<model::Pull>,
    ) = tokio::try_join!(
        part(pool, call, number, "/comments", "comments"),
        part(pool, call, number, "/reviews", "reviews"),
        part(pool, call, number, "/commits", "commits"),
        pull_read,
    )?;
    let review_threads = threads(&comments, pull.as_ref().and_then(|p| p.head.sha.as_deref()));
    let mut discussion: Vec<Value> = comments.iter().filter(|c| !c.thread.as_ref().and_then(|t| t.path.as_deref()).is_some_and(|s| !s.is_empty())).map(|c| json!({"id":c.id,"kind":"issue-comment","author":model::actor(c.author.as_ref()),"body":c.body.as_deref().unwrap_or(""),"createdAt":c.created_at,"editedAt":edited(c),"url":null,"path":null,"reviewState":null})).collect();
    discussion.extend(reviews.iter().map(|r| {
        let state = if r.dismissal.as_ref().and_then(|d| d.dismissed_at.as_deref()).is_some_and(|s| !s.is_empty()) { "DISMISSED" } else { match r.verdict.as_deref() { Some("approve") => "APPROVED", Some("request_changes") => "CHANGES_REQUESTED", _ => "COMMENTED" } };
        json!({"id":r.id,"kind":"review","author":model::actor(r.author.as_ref()),"body":r.body.as_deref().unwrap_or(""),"createdAt":r.submitted_at,"url":null,"path":null,"reviewState":state})
    }));
    discussion.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
    let commits: Vec<Value> = commits.into_iter().map(|c| {
        let mut value = json!({"oid":c.sha,"messageHeadline":c.commit.message.split('\n').next().unwrap_or(""),"committedDate":c.commit.committer.as_ref().and_then(|p| p.date.as_deref()).or_else(|| c.commit.author.as_ref().and_then(|p| p.date.as_deref())).unwrap_or("1970-01-01T00:00:00.000Z")});
        if let Some(stats) = c.stats { if let Some(additions) = stats.additions { value["additions"] = additions.value(); } if let Some(deletions) = stats.deletions { value["deletions"] = deletions.value(); } }
        value
    }).collect();
    Ok(
        json!({"commentCount":discussion.len(),"comments":discussion,"commentsTruncated":comments_truncated || reviews_truncated,"reviewThreadsTruncated":comments_truncated,"reviewThreads":review_threads,"commits":commits}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn groups_inline_comments_and_marks_outdated() {
        let comments: Vec<model::Comment> = serde_json::from_value(json!([
            {"id":"a","createdAt":"2026-01-01","body":"first","thread":{"id":"t","path":"src/lib.rs","side":"left","endLine":"8","version":{"headSha":"old"}}},
            {"id":"b","createdAt":"2026-01-02","body":"reply","thread":{"id":"t","path":"src/lib.rs"}},
            {"id":"c","createdAt":"2026-01-03","body":"discussion"}
        ])).unwrap();
        let result = threads(&comments, Some("new"));
        assert_eq!(result.len(), 1);
        assert_eq!(result[0]["line"], 8);
        assert_eq!(result[0]["side"], "left");
        assert_eq!(result[0]["isOutdated"], true);
        assert_eq!(result[0]["comments"].as_array().unwrap().len(), 2);
    }
    #[tokio::test]
    async fn empty_activity_matches_recorded_requests() {
        use super::super::super::v1_bridge::Clock;
        use crate::forge::native::{
            ForgeHttpConfig,
            replay::{Exchange, ReplayServer},
        };
        use crate::secrets::SecretValue;
        let server = ReplayServer::start(vec![
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7/comments?pageSize=100", 200).expect_header("authorization", "Bearer test-token").json(json!({"comments":[]})),
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7/reviews?pageSize=100", 200).expect_header("authorization", "Bearer test-token").json(json!({"reviews":[]})),
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7/commits?pageSize=100", 200).expect_header("authorization", "Bearer test-token").json(json!({"commits":[]})),
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7", 200).expect_header("authorization", "Bearer test-token").json(json!({"number":7,"title":"Change","webUrl":"https://cursor.com/codebase/acme/web/pull/7","head":{"ref":"feature"},"base":{"ref":"main"}})),
        ], "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            cwd: ".".into(),
            host: "origin.cursor.com".into(),
            repository: "acme/web".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        assert_eq!(
            activity(&pool, &call, 7).await.unwrap(),
            json!({"comments":[],"commentCount":0,"commentsTruncated":false,"reviewThreadsTruncated":false,"reviewThreads":[],"commits":[]})
        );
        server.finish().unwrap();
    }
    #[tokio::test]
    async fn paginated_comments_match_interleaved_recording() {
        use super::super::super::v1_bridge::Clock;
        use crate::forge::native::{
            ForgeHttpConfig,
            replay::{Exchange, ReplayServer},
        };
        use crate::secrets::SecretValue;
        let server = ReplayServer::start(vec![
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7/comments?pageSize=100", 200).json(json!({"comments":[{"id":"c1","body":"Hello","createdAt":"2026-01-01","thread":{"id":"t","path":"a.txt","side":"right","endLine":1}}],"nextPageToken":"page-2"})),
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7/reviews?pageSize=100", 200).json(json!({"reviews":[]})),
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7/commits?pageSize=100", 200).json(json!({"commits":[]})),
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7", 200).json(json!({"number":7,"title":"Change","webUrl":"https://cursor.com/codebase/acme/web/pull/7","head":{"ref":"feature"},"base":{"ref":"main"}})),
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7/comments?pageSize=100&pageToken=page-2", 200).json(json!({"comments":[{"id":"c2","body":"Reply","createdAt":"2026-01-01","thread":{"id":"t","path":"a.txt","side":"right","endLine":1}}]})),
        ], "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            cwd: ".".into(),
            host: "origin.cursor.com".into(),
            repository: "acme/web".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let result = activity(&pool, &call, 7).await.unwrap();
        assert_eq!(
            result["reviewThreads"][0]["comments"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(result["commentsTruncated"], false);
        server.finish().unwrap();
    }
}
