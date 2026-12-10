//! Forgejo write operations shared by the provider implementation.

use super::{ForgejoProvider, api, branch::encode_component, http, json as fj};
use crate::forge::native::{
    ForgeMethod,
    providers::v1_bridge::{Call, Failure, FailureReason, V1Result},
};
use serde_json::{Map, Value, json};

impl ForgejoProvider {
    /// `setReaction`, `ForgejoPullRequestProvider.ts:759-785`.
    pub(super) async fn reaction(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        let failure = || Failure::new(FailureReason::Failed);
        let subject = input.get("subjectId").and_then(Value::as_str);
        let mut id = subject.map(str::to_owned);
        if let Some(review_id) = subject.and_then(|value| value.strip_prefix("review:")) {
            if !valid_id(review_id) {
                return Err(failure().into());
            }
            let review: fj::Review = api::read(
                &self.pool,
                call,
                &format!("{}/reviews/{review_id}", Self::pull_path(call, number)),
            )
            .await?;
            let candidate = review
                .html_url
                .as_deref()
                .and_then(|url| url.rsplit_once("#issuecomment-"))
                .map(|(_, id)| id)
                .filter(|id| valid_id(id))
                .ok_or_else(failure)?;
            id = Some(candidate.to_owned());
        }
        if id.as_deref().is_some_and(|id| !valid_id(id)) {
            return Err(failure().into());
        }
        let content = match input.get("content").and_then(Value::as_str) {
            Some("thumbs-up") => "+1",
            Some("thumbs-down") => "-1",
            Some("laugh") => "laugh",
            Some("hooray") => "hooray",
            Some("confused") => "confused",
            Some("heart") => "heart",
            Some("rocket") => "rocket",
            Some("eyes") => "eyes",
            _ => return Err(failure().into()),
        };
        let path = match id {
            Some(id) => format!("{}/issues/comments/{id}/reactions", Self::repo_path(call)),
            None => format!("{}/reactions", Self::issue_path(call, number)),
        };
        let reacted = input
            .get("reacted")
            .and_then(Value::as_bool)
            .ok_or_else(failure)?;
        http::request(
            &self.pool,
            call,
            if reacted {
                ForgeMethod::Post
            } else {
                ForgeMethod::Delete
            },
            &path,
            Some(&json!({"content":content})),
        )
        .await?;
        Ok(())
    }

    /// `runAction`, `ForgejoPullRequestProvider.ts:540-587`.
    pub(super) async fn action(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<Option<Value>> {
        let failure = || Failure::new(FailureReason::Failed);
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(failure)?;
        let path = Self::pull_path(call, number);
        match action {
            "merge" => {
                let repo: fj::Repository =
                    api::read(&self.pool, call, &Self::repo_path(call)).await?;
                let delete = repo.default_delete_branch_after_merge.unwrap_or(false);
                let method = input
                    .get("mergeMethod")
                    .and_then(Value::as_str)
                    .unwrap_or("merge");
                let mut body = json!({"Do":if method == "fast-forward" {"fast-forward-only"} else {method},"delete_branch_after_merge":delete});
                if let Some(sha) = input.get("headSha") {
                    body["head_commit_id"] = sha.clone();
                }
                let result = http::request(
                    &self.pool,
                    call,
                    ForgeMethod::Post,
                    &format!("{path}/merge"),
                    Some(&body),
                )
                .await;
                if let Err(error) = result {
                    match error {
                        super::super::v1_bridge::V1Error::Provider(_) if delete => {
                            if !self.get_pull(call, number).await.is_ok_and(|pr| pr.merged) {
                                return Err(error);
                            }
                        }
                        _ => return Err(error),
                    }
                }
                Ok(None)
            }
            "close" | "reopen" => {
                let response = http::request(
                    &self.pool,
                    call,
                    ForgeMethod::Patch,
                    &path,
                    Some(&json!({"state":if action == "close" {"closed"} else {"open"}})),
                )
                .await?;
                let Ok(pr) = response.json::<fj::PullRequest>() else {
                    return Ok(None);
                };
                let mut summary = fj::change_request(&pr);
                if summary["mergeability"] == "unknown" {
                    summary
                        .as_object_mut()
                        .map(|object| object.remove("mergeability"));
                }
                if pr.additions.is_none() {
                    summary
                        .as_object_mut()
                        .map(|object| object.remove("additions"));
                }
                if pr.deletions.is_none() {
                    summary
                        .as_object_mut()
                        .map(|object| object.remove("deletions"));
                }
                if !pr.head.sha.trim().is_empty() {
                    summary["headSha"] = json!(pr.head.sha);
                }
                Ok(Some(summary))
            }
            "update-branch" => {
                let method = input
                    .get("updateMethod")
                    .and_then(Value::as_str)
                    .unwrap_or("merge");
                http::request(
                    &self.pool,
                    call,
                    ForgeMethod::Post,
                    &format!("{path}/update?style={method}"),
                    None,
                )
                .await?;
                Ok(None)
            }
            _ => Err(failure().into()),
        }
    }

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

fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit())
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
    async fn writes_match_recorded_helper_contracts() {
        use crate::forge::native::{
            providers::v1_bridge::{V1Error, V1Provider},
            replay::{ContractFixture, run_contract},
        };
        for recorded in [
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-update-success.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-comment-success.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-submit-review-success.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-request-reviewers-success.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-set-reaction-success.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-set-labels-success.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-run-action-merge.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-run-action-update-branch.json"
            ),
        ] {
            let fixture = ContractFixture::parse(recorded).unwrap();
            let method = fixture.rpc.method.clone();
            run_contract(&fixture, "fixture-token", move |target| async move {
                let provider = ForgejoProvider::new(
                    ClientPool::new(ForgeHttpConfig::default()).with_transport(&target.origin),
                );
                let call = Call {
                    cwd: "/repo".into(),
                    host: "forgejo.example".into(),
                    repository: "acme/web".into(),
                    origin: "https://forgejo.example".into(),
                    token: target.token,
                    identity: None,
                    fence: None,
                    clock: Clock::fixed("2026-01-01T00:00:00.000Z"),
                };
                let input = target.params.as_object().unwrap();
                let result = match method.as_str() {
                    "pr.update" => provider.update_change_request(&call, 7, input).await,
                    "pr.comment" => {
                        provider
                            .comment(&call, 7, input["body"].as_str().unwrap())
                            .await
                    }
                    "pr.submit_review" => provider.submit_review(&call, 7, input).await,
                    "pr.request_reviewers" => provider.set_reviewer_request(&call, 7, input).await,
                    "pr.set_reaction" => provider.set_reaction(&call, 7, input).await,
                    "pr.set_labels" => provider.set_labels(&call, 7, input).await,
                    "pr.run_action" => provider
                        .run_action(&call, 7, input)
                        .await
                        .map(|value| assert!(value.is_none())),
                    _ => unreachable!(),
                };
                result.map_err(|error| match error {
                    V1Error::Provider(failure) => provider.forge_error(failure, false),
                    V1Error::Forge(error) => error,
                })?;
                Ok(json!({}))
            })
            .await
            .unwrap();
        }
    }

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

    #[tokio::test]
    async fn close_action_and_issue_reaction_are_sent() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("PATCH", "/api/v1/repos/o/r/pulls/7", 200)
                    .expect_header("authorization", "token fixture-token")
                    .expect_json(json!({"state":"closed"}))
                    .json(json!({})),
                Exchange::new("POST", "/api/v1/repos/o/r/issues/7/reactions", 200)
                    .expect_header("authorization", "token fixture-token")
                    .expect_json(json!({"content":"+1"}))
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
        assert_eq!(
            provider
                .action(&call, 7, json!({"action":"close"}).as_object().unwrap())
                .await
                .unwrap(),
            None
        );
        provider
            .reaction(
                &call,
                7,
                json!({"content":"thumbs-up","reacted":true})
                    .as_object()
                    .unwrap(),
            )
            .await
            .unwrap();
        server.finish().unwrap();
    }
}
