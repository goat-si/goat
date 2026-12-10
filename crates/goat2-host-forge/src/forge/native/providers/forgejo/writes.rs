//! Forgejo write operations shared by the provider implementation.

use super::{ForgejoProvider, branch::encode_component, http};
use crate::forge::native::{
    ForgeMethod,
    providers::v1_bridge::{Call, Failure, FailureReason, V1Result},
};
use serde_json::{Map, Value, json};

impl ForgejoProvider {
    /// `updateChangeRequest`, `ForgejoPullRequestProvider.ts:588-597`.
    pub(super) async fn update_pr(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        let mut body = Map::new();
        for key in ["title", "body"] {
            if let Some(value) = input.get(key) {
                body.insert(key.into(), value.clone());
            }
        }
        http::request(
            &self.pool,
            call,
            ForgeMethod::Patch,
            &Self::pull_path(call, number),
            Some(&Value::Object(body)),
        )
        .await?;
        Ok(())
    }

    /// `comment`, `ForgejoPullRequestProvider.ts:598-604`.
    pub(super) async fn add_comment(&self, call: &Call, number: u32, body: &str) -> V1Result<()> {
        let path = format!("{}/comments", Self::issue_path(call, number));
        http::request(
            &self.pool,
            call,
            ForgeMethod::Post,
            &path,
            Some(&json!({"body":body})),
        )
        .await?;
        Ok(())
    }

    /// `updateComment`, `ForgejoPullRequestProvider.ts:605-611`.
    pub(super) async fn edit_comment(
        &self,
        call: &Call,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        let id = input
            .get("commentId")
            .and_then(Value::as_str)
            .ok_or_else(|| Failure::new(FailureReason::Failed))?;
        let path = format!(
            "{}/issues/comments/{}",
            Self::repo_path(call),
            encode_component(id)
        );
        let body = input
            .get("body")
            .and_then(Value::as_str)
            .ok_or_else(|| Failure::new(FailureReason::Failed))?;
        let body = json!({"body":body});
        http::request(&self.pool, call, ForgeMethod::Patch, &path, Some(&body)).await?;
        Ok(())
    }

    /// `setReviewerRequest`, `ForgejoPullRequestProvider.ts:674-680`.
    pub(super) async fn reviewer_request(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        let failure = || Failure::new(FailureReason::Failed);
        let requested = input
            .get("requested")
            .and_then(Value::as_bool)
            .ok_or_else(failure)?;
        let reviewers = input
            .get("reviewers")
            .and_then(Value::as_array)
            .ok_or_else(failure)?
            .iter()
            .map(|reviewer| {
                reviewer
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(failure)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let path = format!("{}/requested_reviewers", Self::pull_path(call, number));
        let method = if requested {
            ForgeMethod::Post
        } else {
            ForgeMethod::Delete
        };
        http::request(
            &self.pool,
            call,
            method,
            &path,
            Some(&json!({"reviewers":reviewers})),
        )
        .await?;
        Ok(())
    }

    /// `submitReview`, `ForgejoPullRequestProvider.ts:612-641`.
    pub(super) async fn review(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        let failure = || Failure::new(FailureReason::Failed);
        let pr = self.get_pull(call, number).await?;
        let event = match input.get("verdict").and_then(Value::as_str) {
            Some("approve") => "APPROVED",
            Some("request-changes") => "REQUEST_CHANGES",
            Some("comment") => "COMMENT",
            _ => return Err(failure().into()),
        };
        let comments = input
            .get("comments")
            .and_then(Value::as_array)
            .ok_or_else(failure)?;
        let mut mapped = Vec::with_capacity(comments.len());
        for comment in comments {
            let position = comment
                .get("position")
                .and_then(Value::as_object)
                .ok_or_else(failure)?;
            let kind = position
                .get("kind")
                .and_then(Value::as_str)
                .ok_or_else(failure)?;
            let old = kind == "deleted"
                || (kind == "context"
                    && position.get("side").and_then(Value::as_str) == Some("left"));
            let path = if old {
                comment
                    .get("oldPath")
                    .filter(|value| !value.is_null())
                    .or_else(|| comment.get("path"))
            } else {
                comment.get("path")
            }
            .and_then(Value::as_str)
            .ok_or_else(failure)?;
            let body = comment
                .get("body")
                .and_then(Value::as_str)
                .ok_or_else(failure)?;
            let line = position
                .get(if old { "oldLine" } else { "newLine" })
                .ok_or_else(failure)?;
            mapped.push(json!({"path":path,"body":body,"old_position":if old {line.clone()} else {json!(0)},"new_position":if old {json!(0)} else {line.clone()}}));
        }
        let sha = input
            .get("expectedHeadSha")
            .and_then(Value::as_str)
            .unwrap_or(&pr.head.sha);
        let body = input.get("body").ok_or_else(failure)?;
        let path = format!("{}/reviews", Self::pull_path(call, number));
        http::request(
            &self.pool,
            call,
            ForgeMethod::Post,
            &path,
            Some(&json!({"event":event,"body":body,"commit_id":sha,"comments":mapped})),
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::{
        ForgeHttpConfig,
        providers::v1_bridge::{ClientPool, Clock},
        replay::{Exchange, ReplayServer},
    };
    use crate::secrets::SecretValue;

    #[tokio::test]
    async fn writes_send_the_expected_paths_and_json() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("PATCH", "/api/v1/repos/o/r/pulls/7", 200)
                    .expect_header("authorization", "token fixture-token")
                    .expect_json(json!({"title":"new"}))
                    .json(json!({})),
                Exchange::new("POST", "/api/v1/repos/o/r/issues/7/comments", 201)
                    .expect_header("authorization", "token fixture-token")
                    .expect_json(json!({"body":"hello"}))
                    .json(json!({})),
                Exchange::new("PATCH", "/api/v1/repos/o/r/issues/comments/a%2Fb", 200)
                    .expect_header("authorization", "token fixture-token")
                    .expect_json(json!({"body":"edited"}))
                    .json(json!({})),
                Exchange::new(
                    "DELETE",
                    "/api/v1/repos/o/r/pulls/7/requested_reviewers",
                    200,
                )
                .expect_header("authorization", "token fixture-token")
                .expect_json(json!({"reviewers":["alice","bob"]}))
                .json(json!({})),
            ],
            "fixture-token",
        )
        .await;
        let provider = ForgejoProvider::new(
            ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin()),
        );
        let call = Call {
            cwd: "/".into(),
            host: "example.test".into(),
            repository: "o/r".into(),
            origin: server.origin().into(),
            token: SecretValue::new("fixture-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        provider
            .update_pr(
                &call,
                7,
                json!({"title":"new", "baseRefName":"ignored"})
                    .as_object()
                    .unwrap(),
            )
            .await
            .unwrap();
        provider.add_comment(&call, 7, "hello").await.unwrap();
        provider
            .edit_comment(
                &call,
                json!({"commentId":"a/b", "body":"edited"})
                    .as_object()
                    .unwrap(),
            )
            .await
            .unwrap();
        provider
            .reviewer_request(
                &call,
                7,
                json!({"requested":false,"reviewers":[{"id":"alice"},{"id":"bob"}]})
                    .as_object()
                    .unwrap(),
            )
            .await
            .unwrap();
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn review_uses_original_path_and_head_for_deleted_lines() {
        let pull = json!({"number":7,"title":"work","body":null,"html_url":"https://example.test/o/r/pulls/7","user":null,"state":"open","merged":false,"head":{"ref":"topic","sha":"head","repo":null},"base":{"ref":"main","sha":"base","repo":null},"created_at":"date","updated_at":"date","closed_at":null,"merged_at":null,"labels":null});
        let server = ReplayServer::start(vec![
            Exchange::new("GET", "/api/v1/repos/o/r/pulls/7", 200).expect_header("authorization", "token fixture-token").json(pull),
            Exchange::new("POST", "/api/v1/repos/o/r/pulls/7/reviews", 200).expect_header("authorization", "token fixture-token").expect_json(json!({"event":"APPROVED","body":"ok","commit_id":"head","comments":[{"path":"old","body":"fix","old_position":4,"new_position":0}]})).json(json!({})),
        ], "fixture-token").await;
        let provider = ForgejoProvider::new(
            ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin()),
        );
        let call = Call {
            cwd: "/".into(),
            host: "example.test".into(),
            repository: "o/r".into(),
            origin: server.origin().into(),
            token: SecretValue::new("fixture-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        provider.review(&call, 7, json!({"verdict":"approve","body":"ok","comments":[{"path":"new","oldPath":"old","body":"fix","position":{"kind":"deleted","oldLine":4}}]}).as_object().unwrap()).await.unwrap();
        server.finish().unwrap();
    }
}
