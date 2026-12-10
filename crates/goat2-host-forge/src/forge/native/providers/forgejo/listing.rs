//! Driver's branch discovery list operation.

use super::super::v1_bridge::{Call, V1Error, mapping};
use super::{ForgejoProvider, branch, driver, http, json};
use crate::forge::{ForgeError, native::ForgeMethod};
use serde_json::{Value, json};

impl ForgejoProvider {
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
}
