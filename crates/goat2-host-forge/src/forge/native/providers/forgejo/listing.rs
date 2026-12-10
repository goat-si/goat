//! Driver's branch discovery list operation.

use super::super::v1_bridge::{Call, V1Error, list_cursor, mapping};
use super::{ForgejoProvider, api, branch, driver, http, json};
use crate::forge::{ForgeError, PullRequestListRef, native::ForgeMethod};
use goat2_contracts::{PullRequestInvolvement, PullRequestListState, PullRequestSummary};
use serde_json::{Value, json};

impl ForgejoProvider {
    /// `listPullRequests`, `forgejo.ts:128-174`; `listChangeRequests`, `ForgejoPullRequestProvider.ts:295-355`.
    pub(super) async fn list_reads(
        &self,
        call: &Call,
        request: &PullRequestListRef,
        scope_id: &str,
    ) -> Result<Value, ForgeError> {
        let to_error = |error| match error {
            V1Error::Provider(failure) => driver::forge_error(failure, true),
            V1Error::Forge(error) => error,
        };
        if matches!(
            request.involvement,
            PullRequestInvolvement::Assigned | PullRequestInvolvement::Mentions
        ) {
            return Err(ForgeError::Unavailable);
        }
        if let Some(branch) = branch::head_query_branch(request.query.as_deref())? {
            if request.state != PullRequestListState::Open
                || request.involvement != PullRequestInvolvement::All
                || request.cursor.is_some()
            {
                return Err(ForgeError::BadRequest);
            }
            return self
                .branch_list(call, branch, usize::from(request.limit), scope_id)
                .await;
        }
        if request.query.is_some() || request.involvement == PullRequestInvolvement::Reviewing {
            return Err(ForgeError::BadRequest);
        }
        let viewer = if request.involvement == PullRequestInvolvement::Authored {
            Some(self.get_viewer(call).await.map_err(to_error)?)
        } else {
            None
        };
        let state = match request.state {
            PullRequestListState::All => "all",
            PullRequestListState::Open => "open",
            PullRequestListState::Closed | PullRequestListState::Merged => "closed",
        };
        let query = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query
                .append_pair("state", state)
                .append_pair("sort", "recentupdate");
            if let Some(viewer) = viewer {
                query.append_pair("poster", &viewer);
            }
            query.finish()
        };
        let path = format!("{}/pulls?{}", Self::repo_path(call), query);
        let first_path = format!("{path}&limit=50&page=1");
        let response = http::request_list_first(&self.pool, call, &first_path)
            .await
            .map_err(to_error)?;
        if response.status() == 400 {
            if request.involvement != PullRequestInvolvement::Authored {
                return Err(ForgeError::Transport);
            }
            return Ok(
                json!({"scopeId":scope_id,"host":call.host,"repository":call.repository,"items":[],"truncated":false,"continues":false}),
            );
        }
        let first: Option<Vec<Option<json::PullRequest>>> =
            response.json().map_err(|_| ForgeError::Transport)?;
        let first = first.unwrap_or_default();
        let first_more = !first.is_empty()
            && response.header("link").is_none_or(|link| {
                let lower = link.to_ascii_lowercase();
                lower.contains("rel=next") || lower.contains("rel=\"next")
            });
        let page_size = if first.is_empty() { 50 } else { first.len() };
        let offset = request
            .cursor
            .as_ref()
            .map_or(0, |cursor| cursor.delivered as usize);
        let first_index = offset / page_size + 1;
        let mut index = first_index;
        let mut more = true;
        let mut consumed = 0usize;
        let mut fetched: Vec<PullRequestSummary> = Vec::new();
        let now = call.now_iso();
        while more && fetched.len() < usize::from(request.limit) {
            let (rows, has_more) = if index == 1 {
                (first.clone(), first_more)
            } else {
                api::read_page::<Option<json::PullRequest>>(&self.pool, call, &path, index)
                    .await
                    .map_err(to_error)?
            };
            let start = if index == first_index {
                offset % page_size
            } else {
                0
            };
            let before = consumed;
            for row in rows.iter().skip(start) {
                if fetched.len() >= usize::from(request.limit) {
                    break;
                }
                consumed += 1;
                let Some(row) = row else {
                    continue;
                };
                let value = json::change_request(row);
                if request.state != PullRequestListState::All
                    && value["state"].as_str()
                        != Some(match request.state {
                            PullRequestListState::Open => "open",
                            PullRequestListState::Closed => "closed",
                            PullRequestListState::Merged => "merged",
                            PullRequestListState::All => "all",
                        })
                {
                    continue;
                }
                let number = u32::try_from(row.number).map_err(|_| ForgeError::Transport)?;
                driver::check_link(&call.origin, &call.repository, number, &row.html_url)?;
                let value =
                    mapping::to_summary(&call.host, &call.repository, number, &value, &now)?;
                fetched.push(serde_json::from_value(value).map_err(|_| ForgeError::Transport)?);
            }
            more = has_more || rows.len().saturating_sub(start) > consumed - before;
            index += 1;
        }
        let items = list_cursor::exclude_seen_at_boundary(request.cursor.as_ref(), fetched.clone());
        let mut result = json!({"scopeId":scope_id,"host":call.host,"repository":call.repository,"items":items,"truncated":more,"continues":true});
        if more && !fetched.is_empty() {
            let advance = u32::try_from(consumed).map_err(|_| ForgeError::PayloadTooLarge)?;
            result["nextCursor"] = serde_json::to_value(list_cursor::list_cursor_at(
                request, scope_id, &fetched, advance, None,
            )?)
            .map_err(|_| ForgeError::Transport)?;
        }
        Ok(result)
    }

    /// Branch discovery in `forgejo.ts:145-151`, backed by `gitea-branch.ts:56-99`.
    pub(super) async fn branch_list(
        &self,
        call: &Call,
        branch_name: &str,
        limit: usize,
        scope_id: &str,
    ) -> Result<Value, ForgeError> {
        let (pulls, truncated) =
            branch::find_branch_pull_requests(&call.repository, branch_name, |path| async move {
                let response = http::request(&self.pool, call, ForgeMethod::Get, &path, None)
                    .await
                    .map_err(|error| match error {
                        V1Error::Provider(failure) => driver::forge_error(failure, true),
                        V1Error::Forge(error) => error,
                    })?;
                let rows: Option<Vec<json::PullRequest>> =
                    response.json().map_err(|_| ForgeError::Transport)?;
                let rows = rows.unwrap_or_default();
                let more = !rows.is_empty()
                    && response.header("link").map_or(rows.len() >= 50, |link| {
                        let link = link.to_ascii_lowercase();
                        link.contains("rel=next") || link.contains("rel=\"next")
                    });
                Ok((rows, more))
            })
            .await?;
        let total = pulls.len();
        let mut items = Vec::new();
        let now = call.now_iso();
        for pull in pulls.iter().take(limit) {
            let number = u32::try_from(pull.number).map_err(|_| ForgeError::Transport)?;
            driver::check_link(&call.origin, &call.repository, number, &pull.html_url)?;
            items.push(mapping::to_summary(
                &call.host,
                &call.repository,
                number,
                &json::change_request(pull),
                &now,
            )?);
        }
        Ok(
            json!({"scopeId":scope_id,"host":call.host,"repository":call.repository,"items":items,
            "truncated":truncated || total > limit,"continues":false}),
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
    async fn regular_list_matches_recorded_helper_contract() {
        use crate::forge::native::replay::{ContractFixture, run_contract};
        for recorded in [
            include_str!("../../../../../tests/fixtures/forge-contract/forgejo/pr-list-all.json"),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-list-cursor.json"
            ),
            include_str!("../../../../../tests/fixtures/forge-contract/forgejo/pr-list-head.json"),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-list-head-fallback.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-list-authored.json"
            ),
        ] {
            let fixture = ContractFixture::parse(recorded).unwrap();
            run_contract(&fixture, "fixture-token", |target| async move {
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
                let request = PullRequestListRef {
                    cwd: call.cwd.clone().into(),
                    host: call.host.clone(),
                    repository: call.repository.clone(),
                    query: target
                        .params
                        .get("query")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    author: None,
                    draft: None,
                    review: None,
                    checks: None,
                    labels: None,
                    state: PullRequestListState::Open,
                    involvement: if target.params["involvement"] == "authored" {
                        PullRequestInvolvement::Authored
                    } else {
                        PullRequestInvolvement::All
                    },
                    limit: u8::try_from(target.params["limit"].as_u64().unwrap()).unwrap(),
                    cursor: target
                        .params
                        .get("cursor")
                        .map(|v| serde_json::from_value(v.clone()).unwrap()),
                };
                provider.list_reads(&call, &request, "fixture-scope").await
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn branch_discovery_replays_filtered_request_and_maps_row() {
        let pull = json!({"number":7,"title":"work","body":null,"html_url":"https://example.test/o/r/pulls/7","user":null,"state":"open","merged":false,"head":{"ref":"topic","sha":"head","repo":{"full_name":"o/r"}},"base":{"ref":"main","sha":"base","repo":{"full_name":"o/r"}},"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z","closed_at":null,"merged_at":null,"labels":null});
        let server = ReplayServer::start(vec![Exchange::new("GET", "/api/v1/repos/o/r/pulls?state=open&sort=recentupdate&limit=50&head=topic&page=1", 200).expect_header("authorization", "token fixture-token").json(json!([pull]))], "fixture-token").await;
        let provider = ForgejoProvider::new(
            ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin()),
        );
        let call = Call {
            cwd: "/".into(),
            host: "example.test".into(),
            repository: "o/r".into(),
            origin: "https://example.test".into(),
            token: SecretValue::new("fixture-token"),
            identity: None,
            fence: None,
            clock: Clock::fixed("2026-01-01T00:00:00.000Z"),
        };
        let list = provider
            .branch_list(&call, "topic", 10, "scope")
            .await
            .unwrap();
        assert_eq!(list["items"][0]["number"], 7);
        assert_eq!(list["truncated"], false);
        assert_eq!(list["continues"], false);
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn regular_list_filters_closed_unmerged_rows_for_merged_state() {
        let pull = |number, merged| json!({"number":number,"title":"work","body":null,"html_url":format!("https://example.test/o/r/pulls/{number}"),"user":null,"state":"closed","merged":merged,"head":{"ref":"topic","sha":"head","repo":{"full_name":"o/r"}},"base":{"ref":"main","sha":"base","repo":{"full_name":"o/r"}},"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z","closed_at":null,"merged_at":null,"labels":null});
        let server = ReplayServer::start(
            vec![
                Exchange::new(
                    "GET",
                    "/api/v1/repos/o/r/pulls?state=closed&sort=recentupdate&limit=50&page=1",
                    200,
                )
                .expect_header("authorization", "token fixture-token")
                .header("link", "<https://example.test/>; rel=last")
                .json(json!([pull(1, false), pull(2, true)])),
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
            origin: "https://example.test".into(),
            token: SecretValue::new("fixture-token"),
            identity: None,
            fence: None,
            clock: Clock::fixed("2026-01-01T00:00:00.000Z"),
        };
        let request = PullRequestListRef {
            cwd: "/".into(),
            host: call.host.clone(),
            repository: call.repository.clone(),
            query: None,
            author: None,
            draft: None,
            review: None,
            checks: None,
            labels: None,
            state: PullRequestListState::Merged,
            involvement: PullRequestInvolvement::All,
            limit: 10,
            cursor: None,
        };
        let list = provider.list_reads(&call, &request, "scope").await.unwrap();
        assert_eq!(list["items"].as_array().unwrap().len(), 1);
        assert_eq!(list["items"][0]["number"], 2);
        assert_eq!(list["truncated"], false);
        server.finish().unwrap();
    }
}
