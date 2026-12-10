//! Forgejo reviewer and label candidates.
use super::super::v1_bridge::{Call, Failure, FailureReason, V1Result};
use super::{ForgejoProvider, api, http, json};
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};

impl ForgejoProvider {
    /// `listReviewerCandidates`, `ForgejoPullRequestProvider.ts:642-673`.
    pub(super) async fn reviewers(&self, call: &Call, number: u32) -> V1Result<Value> {
        let pr = self.get_pull(call, number).await?;
        let users: Vec<json::User> = api::read_array(
            &self.pool,
            call,
            &format!("{}/assignees", Self::repo_path(call)),
        )
        .await?;
        let mut candidates = Vec::new();
        for user in &users {
            if pr
                .user
                .as_ref()
                .is_some_and(|author| author.login == user.login)
            {
                continue;
            }
            let mut actor = json::actor(Some(user));
            if actor.is_null() {
                continue;
            }
            actor["id"] = json!(user.login);
            actor["kind"] = json!("user");
            actor["isRequested"] = json!(
                pr.requested_reviewers
                    .as_ref()
                    .is_some_and(|rows| rows.iter().any(|row| row.login == user.login))
            );
            candidates.push(actor);
        }
        Ok(json!({"candidates":candidates,"truncated":false}))
    }

    /// `listLabelCandidates`, `ForgejoPullRequestProvider.ts:681-697`.
    pub(super) async fn labels(&self, call: &Call, number: u32) -> V1Result<Value> {
        let pr = self.get_pull(call, number).await?;
        let (labels, truncated): (Vec<json::Label>, _) = api::page(
            &self.pool,
            call,
            &format!("{}/labels", Self::repo_path(call)),
            500,
        )
        .await?;
        let candidates: Vec<_> = labels.iter().map(|label| json!({"name":label.name,"color":label.color,"description":label.description,"isApplied":pr.labels.as_ref().is_some_and(|rows| rows.iter().any(|row| row.id == label.id))})).collect();
        Ok(json!({"candidates":candidates,"truncated":truncated}))
    }

    /// `setLabels`, `ForgejoPullRequestProvider.ts:739-758`.
    pub(super) async fn set_labels_read(
        &self,
        call: &Call,
        number: u32,
        input: &serde_json::Map<String, Value>,
    ) -> V1Result<()> {
        let failure = || Failure::new(FailureReason::Failed);
        let requested = input
            .get("labels")
            .and_then(Value::as_array)
            .ok_or_else(failure)?;
        let requested = requested
            .iter()
            .map(|item| item.as_str().ok_or_else(failure))
            .collect::<Result<Vec<_>, _>>()?;
        let applied = input
            .get("applied")
            .and_then(Value::as_bool)
            .ok_or_else(failure)?;
        let (labels, _): (Vec<json::Label>, _) = api::page(
            &self.pool,
            call,
            &format!("{}/labels", Self::repo_path(call)),
            500,
        )
        .await?;
        let selected: Vec<_> = labels
            .iter()
            .filter(|label| requested.contains(&label.name.as_str()))
            .collect();
        if selected.len() != requested.len() {
            return Err(failure().into());
        }
        let path = format!("{}/labels", Self::issue_path(call, number));
        if applied {
            http::request(
                &self.pool,
                call,
                ForgeMethod::Post,
                &path,
                Some(&json!({"labels":selected.iter().map(|label| label.id).collect::<Vec<_>>()})),
            )
            .await?;
        } else {
            for label in selected {
                http::request(
                    &self.pool,
                    call,
                    ForgeMethod::Delete,
                    &format!("{path}/{}", label.id),
                    None,
                )
                .await?;
            }
        }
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
    async fn candidates_match_recorded_helper_contracts() {
        use crate::forge::native::{
            providers::v1_bridge::{V1Error, V1Provider},
            replay::{ContractFixture, run_contract},
        };
        for recorded in [
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-reviewer-candidates-success.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-label-candidates-success.json"
            ),
        ] {
            let fixture = ContractFixture::parse(recorded).unwrap();
            let reviewer = fixture.rpc.method == "pr.reviewer_candidates";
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
                let result = if reviewer {
                    provider.reviewer_candidates(&call, 7, None).await
                } else {
                    provider.label_candidates(&call, 7).await
                };
                result.map_err(|error| match error {
                    V1Error::Provider(failure) => provider.forge_error(failure, false),
                    V1Error::Forge(error) => error,
                })
            })
            .await
            .unwrap();
        }
    }
    #[tokio::test]
    async fn applies_found_label_ids() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/v1/repos/o/r/labels?limit=50&page=1", 200)
                    .expect_header("authorization", "token fixture-token")
                    .header("link", "<x>; rel=last")
                    .json(json!([{"id":12,"name":"bug"}])),
                Exchange::new("POST", "/api/v1/repos/o/r/issues/7/labels", 200)
                    .expect_header("authorization", "token fixture-token")
                    .expect_json(json!({"labels":[12]}))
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
            .set_labels_read(
                &call,
                7,
                json!({"labels":["bug"],"applied":true})
                    .as_object()
                    .unwrap(),
            )
            .await
            .unwrap();
        server.finish().unwrap();
    }
}
