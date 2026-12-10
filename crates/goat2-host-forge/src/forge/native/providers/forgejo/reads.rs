//! Forgejo detail and timeline reads.
use super::super::v1_bridge::{Call, ContentsInput, Failure, FailureReason, V1Result};
use super::{ForgejoProvider, api, branch::encode_component, capabilities, json, required_checks};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

impl ForgejoProvider {
    /// `getChangeRequest` and `readChecks`, `ForgejoPullRequestProvider.ts:249-285,364-394`.
    pub(super) async fn detail_read(&self, call: &Call, number: u32) -> V1Result<Value> {
        let pr = self.get_pull(call, number).await?;
        let repo: json::Repository = api::read(&self.pool, call, &Self::repo_path(call)).await?;
        let viewer = self.get_viewer(call).await?;
        let checks = self.read_checks(call, &pr).await?;
        let mut result = json::change_request(&pr);
        result["headSha"] = json!(pr.head.sha);
        result["body"] = json!(pr.body.as_deref().unwrap_or(""));
        result["changedFiles"] = json!(pr.changed_files.unwrap_or(0));
        result["reviewers"] = json!(
            pr.requested_reviewers
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|user| json::actor(Some(user)))
                .filter(|actor| !actor.is_null())
                .collect::<Vec<_>>()
        );
        result["checks"] = json!(checks);
        result["baseComparison"] = json!(match pr.merge_base.as_deref() {
            None | Some("") => "unknown",
            Some(base) if base == pr.base.sha => "up-to-date",
            _ => "behind",
        });
        result["viewerPermissions"] = capabilities::permissions(&repo, &pr, &viewer);
        result["mergeCapabilities"] = json!({"merge":repo.allow_merge_commits.unwrap_or(true),"squash":repo.allow_squash_merge.unwrap_or(true),"rebase":repo.allow_rebase.unwrap_or(true),"fast-forward":repo.allow_fast_forward_only_merge.unwrap_or(false)});
        Ok(result)
    }

    async fn read_checks(&self, call: &Call, pr: &json::PullRequest) -> V1Result<Vec<Value>> {
        let path = format!(
            "{}/statuses/{}?sort=recentupdate",
            Self::repo_path(call),
            encode_component(&pr.head.sha)
        );
        let (statuses, _): (Vec<json::Status>, _) = api::page(&self.pool, call, &path, 500).await?;
        let branch = pr
            .base
            .reference
            .split('/')
            .map(encode_component)
            .collect::<Vec<_>>()
            .join("/");
        let path = format!("{}/branches/{branch}", Self::repo_path(call));
        let policy: Value = match api::read(&self.pool, call, &path).await {
            Ok(value) => value,
            Err(super::super::v1_bridge::V1Error::Provider(error))
                if matches!(
                    error.reason,
                    FailureReason::Forbidden | FailureReason::NotFound
                ) =>
            {
                json!({})
            }
            Err(error) => return Err(error),
        };
        if !policy.is_object() {
            return Err(Failure::new(FailureReason::Failed).into());
        }
        let enabled = match policy.get("enable_status_check") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| Failure::new(FailureReason::Failed))?,
        };
        let contexts = match policy.get("status_check_contexts") {
            None | Some(Value::Null) => Vec::new(),
            Some(value) => serde_json::from_value::<Vec<String>>(value.clone())
                .map_err(|_| Failure::new(FailureReason::Failed))?,
        };
        let mut entries: Vec<(&json::Status, Value)> = Vec::new();
        for status in &statuses {
            let name = if status.context.is_empty() {
                "check"
            } else {
                &status.context
            };
            let url = status
                .target_url
                .as_ref()
                .and_then(|url| url::Url::parse(&pr.html_url).ok()?.join(url).ok())
                .map(|url| url.to_string());
            let check = json!({"name":name,"description":status.description.as_deref().filter(|v| !v.is_empty()),"url":url,"status":match status.status.as_str() { "success"=>"success","failure"|"error"=>"failure","skipped"=>"skipped","warning"=>"neutral",_=>"pending" }});
            if let Some(index) = entries.iter().position(|(_, check)| check["name"] == name) {
                let old = entries[index].0;
                let compare = match (
                    chrono::DateTime::parse_from_rfc3339(&status.updated_at),
                    chrono::DateTime::parse_from_rfc3339(&old.updated_at),
                ) {
                    (Ok(a), Ok(b)) => a.cmp(&b),
                    _ => status.updated_at.cmp(&old.updated_at),
                };
                if compare.is_gt()
                    || (compare.is_eq()
                        && (status.id.is_none() || old.id.is_none() || status.id >= old.id))
                {
                    entries[index] = (status, check);
                }
            } else {
                entries.push((status, check));
            }
        }
        entries.sort_by_key(|(_, check)| check["status"] != "failure");
        Ok(required_checks::mark_required_checks(
            &entries
                .into_iter()
                .map(|(_, check)| check)
                .collect::<Vec<_>>(),
            enabled,
            &contexts,
        ))
    }

    /// `getDiffFileContents`, `ForgejoPullRequestProvider.ts:503-539`.
    pub(super) async fn contents_read(
        &self,
        call: &Call,
        input: &ContentsInput,
    ) -> V1Result<Value> {
        let pr = self.get_pull(call, input.number).await?;
        let parent = if let Some(commit) = &input.commit {
            let path = format!(
                "{}/git/commits/{}?files=false&verification=false",
                Self::repo_path(call),
                encode_component(commit)
            );
            let commit: json::Commit = api::read(&self.pool, call, &path).await?;
            commit.parents.first().map(|parent| parent.sha.clone())
        } else {
            Some(
                pr.merge_base
                    .clone()
                    .filter(|sha| !sha.is_empty())
                    .unwrap_or(pr.base.sha.clone()),
            )
        };
        let old = if input.change_type == "new" || parent.is_none() {
            String::new()
        } else {
            self.content(
                call,
                &call.repository,
                parent.as_deref().unwrap_or_default(),
                &input.old_path,
            )
            .await?
        };
        let new = if input.change_type == "deleted" {
            String::new()
        } else {
            let repository = pr
                .head
                .repo
                .as_ref()
                .map_or(call.repository.as_str(), |repo| repo.full_name.as_str());
            self.content(
                call,
                repository,
                input.commit.as_deref().unwrap_or(&pr.head.sha),
                &input.new_path,
            )
            .await?
        };
        Ok(json!({"oldContents":old,"newContents":new}))
    }

    async fn content(
        &self,
        call: &Call,
        repository: &str,
        reference: &str,
        path: &str,
    ) -> V1Result<String> {
        let mut content_call = call.clone();
        content_call.repository = repository.to_owned();
        let path = path
            .split('/')
            .map(encode_component)
            .collect::<Vec<_>>()
            .join("/");
        let path = format!(
            "{}/contents/{}?ref={}",
            Self::repo_path(&content_call),
            path,
            encode_component(reference)
        );
        let body: Value = api::read(&self.pool, &content_call, &path).await?;
        if body.get("encoding").and_then(Value::as_str) != Some("base64") {
            return Err(Failure::new(FailureReason::Failed).into());
        }
        let encoded = body
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| Failure::new(FailureReason::Failed))?;
        // Match Node's Buffer decoder, which accepts URL-safe symbols and ignores other text.
        let mut encoded: String = encoded
            .chars()
            .take_while(|c| *c != '=')
            .filter_map(|c| match c {
                '-' => Some('+'),
                '_' => Some('/'),
                'A'..='Z' | 'a'..='z' | '0'..='9' | '+' | '/' => Some(c),
                _ => None,
            })
            .collect();
        if encoded.len() % 4 == 1 {
            encoded.pop();
        }
        while !encoded.len().is_multiple_of(4) {
            encoded.push('=');
        }
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| Failure::new(FailureReason::Failed))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// `getPermissions`, `ForgejoPullRequestProvider.ts:240-248`.
    pub(super) async fn permissions(&self, call: &Call, number: u32) -> V1Result<Value> {
        let repo: json::Repository = api::read(&self.pool, call, &Self::repo_path(call)).await?;
        let pr = self.get_pull(call, number).await?;
        let viewer = self.get_viewer(call).await?;
        Ok(capabilities::permissions(&repo, &pr, &viewer))
    }

    /// `getChangeRequestActivity`, `ForgejoPullRequestProvider.ts:396-478`.
    pub(super) async fn activity_read(&self, call: &Call, number: u32) -> V1Result<Value> {
        // The v1 provider runs these reads concurrently (Effect.all), so its first pages leave in
        // declaration order and later pages after them. Sending in that order keeps the requests
        // the helper made, one fenced request at a time.
        let issue = Self::issue_path(call, number);
        let pull = Self::pull_path(call, number);
        let repo = Self::repo_path(call);
        let comments: Vec<json::Comment> =
            api::read_array(&self.pool, call, &format!("{issue}/comments")).await?;
        let comments_truncated = comments.len() > 500;
        let reviews_path = format!("{pull}/reviews");
        let commits_path = format!("{pull}/commits?files=false&verification=false");
        let reactions_path = format!("{issue}/reactions");
        let reviews_first = api::read_page(&self.pool, call, &reviews_path, 1).await?;
        let commits_first = api::read_page(&self.pool, call, &commits_path, 1).await?;
        let reactions_first = api::read_page(&self.pool, call, &reactions_path, 1).await?;
        let viewer = self.get_viewer(call).await?;
        let (reviews, reviews_truncated): (Vec<json::Review>, _) =
            api::continue_pages(&self.pool, call, &reviews_path, 500, reviews_first).await?;
        let (commits, _): (Vec<json::Commit>, _) =
            api::continue_pages(&self.pool, call, &commits_path, 500, commits_first).await?;
        let (reactions, _): (Vec<json::Reaction>, _) =
            api::continue_pages(&self.pool, call, &reactions_path, 500, reactions_first).await?;
        let mut inline = Vec::new();
        for review in reviews
            .iter()
            .filter(|r| r.comments_count > 0 && r.state != "PENDING")
        {
            let rows: Vec<json::ReviewComment> = api::read_array(
                &self.pool,
                call,
                &format!("{pull}/reviews/{}/comments", review.id),
            )
            .await?;
            inline.extend(rows);
        }
        let inline_truncated = inline.len() > 500;
        inline.truncate(500);
        let mut entries: Vec<(Value, Option<String>)> = comments
            .iter()
            .take(500)
            .map(|c| (json::comment(c), Some(c.id.to_string())))
            .collect();
        entries.extend(
            reviews
                .iter()
                .filter(|r| r.state != "PENDING" && r.state != "REQUEST_REVIEW")
                .map(|r| {
                    let id = r
                        .html_url
                        .as_deref()
                        .and_then(|url| url.rsplit_once("#issuecomment-"))
                        .map(|(_, id)| id)
                        .filter(|id| {
                            !id.starts_with('0')
                                && !id.is_empty()
                                && id.bytes().all(|b| b.is_ascii_digit())
                        })
                        .map(str::to_owned);
                    (json::review(r), id)
                }),
        );
        entries.extend(inline.iter().map(|c| {
            let mut value = json::comment(&c.comment);
            value["kind"] = json!("review-comment");
            value["path"] = json!(c.path);
            (value, Some(c.comment.id.to_string()))
        }));
        let mut enriched = Vec::new();
        for (mut entry, reaction_id) in entries {
            let reactions: Vec<json::Reaction> = match reaction_id {
                Some(id) => {
                    api::read_array(
                        &self.pool,
                        call,
                        &format!("{repo}/issues/comments/{id}/reactions"),
                    )
                    .await?
                }
                None => Vec::new(),
            };
            entry["reactions"] = json::reactions(&reactions, &viewer);
            enriched.push(entry);
        }
        let threads: Vec<Value> = inline
            .iter()
            .map(|comment| {
                let mut thread = json::review_thread(comment);
                if let Some(enriched) = enriched
                    .iter()
                    .rev()
                    .find(|value| value["id"].as_str() == Some(&comment.comment.id.to_string()))
                {
                    thread["comments"] = json!([enriched]);
                }
                thread
            })
            .collect();
        enriched.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
        let count = enriched.len();
        Ok(
            json!({"comments":enriched,"commentCount":count,"commentsTruncated":comments_truncated || reviews_truncated || inline_truncated,
            "reviewThreads":threads,"commits":commits.iter().map(json::commit).collect::<Vec<_>>(),"reactions":json::reactions(&reactions, &viewer)}),
        )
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
    async fn viewer_permissions_reads_repository_pull_and_viewer() {
        let pull = json!({"number":7,"title":"work","body":null,"html_url":"https://example.test/o/r/pulls/7","user":{"login":"alice"},"state":"open","merged":false,"head":{"ref":"topic","sha":"head","repo":null},"base":{"ref":"main","sha":"base","repo":null},"created_at":"date","updated_at":"date","closed_at":null,"merged_at":null,"labels":null});
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/v1/repos/o/r", 200)
                    .expect_header("authorization", "token fixture-token")
                    .json(json!({"full_name":"o/r", "permissions":{"push":true,"admin":false}})),
                Exchange::new("GET", "/api/v1/repos/o/r/pulls/7", 200)
                    .expect_header("authorization", "token fixture-token")
                    .json(pull),
                Exchange::new("GET", "/api/v1/user", 200)
                    .expect_header("authorization", "token fixture-token")
                    .json(json!({"login":"alice"})),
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
        let result = provider.permissions(&call, 7).await.unwrap();
        assert_eq!(
            result,
            json!({"actions":["merge","close","reopen","update-branch"],"comment":true,"resolve":false,"verdicts":["comment"],"requestReviewers":true,"labels":true,"updateMethods":["merge"]})
        );
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn empty_activity_reads_all_endpoints() {
        let paths = [
            "/api/v1/repos/o/r/issues/7/comments",
            "/api/v1/repos/o/r/pulls/7/reviews?limit=50&page=1",
            "/api/v1/repos/o/r/pulls/7/commits?files=false&verification=false&limit=50&page=1",
            "/api/v1/repos/o/r/issues/7/reactions?limit=50&page=1",
        ];
        let mut exchanges: Vec<_> = paths
            .iter()
            .map(|path| {
                Exchange::new("GET", path, 200)
                    .expect_header("authorization", "token fixture-token")
                    .json(json!([]))
            })
            .collect();
        exchanges.push(
            Exchange::new("GET", "/api/v1/user", 200)
                .expect_header("authorization", "token fixture-token")
                .json(json!({"login":"alice"})),
        );
        let server = ReplayServer::start(exchanges, "fixture-token").await;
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
        let activity = provider.activity_read(&call, 7).await.unwrap();
        assert_eq!(activity["commentCount"], 0);
        assert_eq!(activity["commentsTruncated"], false);
        assert_eq!(activity["reactions"], json!([]));
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn contents_read_uses_merge_base_and_head_repository() {
        let pull = json!({"number":7,"title":"work","body":null,"html_url":"https://example.test/o/r/pulls/7","user":null,"state":"open","merged":false,"head":{"ref":"topic","sha":"head","repo":{"full_name":"fork/r"}},"base":{"ref":"main","sha":"base","repo":null},"merge_base":"common","created_at":"date","updated_at":"date","closed_at":null,"merged_at":null,"labels":null});
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/v1/repos/o/r/pulls/7", 200)
                    .expect_header("authorization", "token fixture-token")
                    .json(pull),
                Exchange::new("GET", "/api/v1/repos/o/r/contents/a%20b?ref=common", 200)
                    .expect_header("authorization", "token fixture-token")
                    .json(json!({"encoding":"base64","content":"b2xk\n"})),
                Exchange::new("GET", "/api/v1/repos/fork/r/contents/new?ref=head", 200)
                    .expect_header("authorization", "token fixture-token")
                    .json(json!({"encoding":"base64","content":"bmV3"})),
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
        let input = ContentsInput {
            number: 7,
            commit: None,
            change_type: "change".into(),
            old_path: "a b".into(),
            new_path: "new".into(),
        };
        assert_eq!(
            provider.contents_read(&call, &input).await.unwrap(),
            json!({"oldContents":"old","newContents":"new"})
        );
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn detail_reads_checks_and_protection() {
        let pull = json!({"number":7,"title":"work","body":"text","html_url":"https://example.test/o/r/pulls/7","user":null,"state":"open","merged":false,"head":{"ref":"topic","sha":"head","repo":null},"base":{"ref":"main","sha":"base","repo":null},"merge_base":"base","created_at":"date","updated_at":"date","closed_at":null,"merged_at":null,"labels":null});
        let server = ReplayServer::start(vec![
            Exchange::new("GET", "/api/v1/repos/o/r/pulls/7", 200).json(pull),
            Exchange::new("GET", "/api/v1/repos/o/r", 200).json(json!({"full_name":"o/r"})),
            Exchange::new("GET", "/api/v1/user", 200).json(json!({"login":"alice"})),
            Exchange::new("GET", "/api/v1/repos/o/r/statuses/head?sort=recentupdate&limit=50&page=1", 200).header("link", "<x>; rel=last").json(json!([{"id":1,"context":"ci","status":"success","description":null,"target_url":null,"updated_at":"2026-01-01T00:00:00Z"}])),
            Exchange::new("GET", "/api/v1/repos/o/r/branches/main", 200).json(json!({"enable_status_check":true,"status_check_contexts":["ci"]})),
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
        let detail = provider.detail_read(&call, 7).await.unwrap();
        assert_eq!(detail["baseComparison"], "up-to-date");
        assert_eq!(detail["checks"][0]["required"], true);
        server.finish().unwrap();
    }
}
