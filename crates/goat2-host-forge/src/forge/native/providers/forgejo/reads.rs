//! Forgejo detail and timeline reads.
use super::super::v1_bridge::{Call, V1Result};
use super::{ForgejoProvider, api, capabilities, json};
use serde_json::{Value, json};

impl ForgejoProvider {
    /// `getPermissions`, `ForgejoPullRequestProvider.ts:240-248`.
    pub(super) async fn permissions(&self, call: &Call, number: u32) -> V1Result<Value> {
        let repo: json::Repository = api::read(&self.pool, call, &Self::repo_path(call)).await?;
        let pr = self.get_pull(call, number).await?;
        let viewer = self.get_viewer(call).await?;
        Ok(capabilities::permissions(&repo, &pr, &viewer))
    }

    /// `getChangeRequestActivity`, `ForgejoPullRequestProvider.ts:396-478`.
    pub(super) async fn activity_read(&self, call: &Call, number: u32) -> V1Result<Value> {
        // The v1 provider batches these reads concurrently; sequential dispatch preserves its
        // returned shape while keeping each fenced request independently ordered.
        let issue = Self::issue_path(call, number);
        let pull = Self::pull_path(call, number);
        let repo = Self::repo_path(call);
        let comments: Vec<json::Comment> =
            api::read_array(&self.pool, call, &format!("{issue}/comments")).await?;
        let comments_truncated = comments.len() > 500;
        let (reviews, reviews_truncated): (Vec<json::Review>, _) =
            api::page(&self.pool, call, &format!("{pull}/reviews"), 500).await?;
        let (commits, _): (Vec<json::Commit>, _) = api::page(
            &self.pool,
            call,
            &format!("{pull}/commits?files=false&verification=false"),
            500,
        )
        .await?;
        let (reactions, _): (Vec<json::Reaction>, _) =
            api::page(&self.pool, call, &format!("{issue}/reactions"), 500).await?;
        let viewer = self.get_viewer(call).await?;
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
}
