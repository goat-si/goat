//! Azure pull request read routes.
use super::super::super::ForgeMethod;
use super::super::v1_wire::{Admitted, ChangeRequest};
use super::{
    AzureDevOps, json_checks, json_pr,
    repo_ref::{self, RepoRef},
    rest::Request,
};
use crate::forge::ForgeError;
use serde_json::Value;

impl AzureDevOps {
    async fn read_json(
        &self,
        repo: &RepoRef,
        credential: &Admitted,
        path: &str,
        query: &[(&str, String)],
        preview: bool,
    ) -> Result<Value, ForgeError> {
        let bytes = self
            .rest
            .request(
                &self.http,
                repo,
                credential,
                Request {
                    path,
                    connection: false,
                    query,
                    method: ForgeMethod::Get,
                    body: None,
                    zip: false,
                    preview,
                    mutation: false,
                },
            )
            .await?;
        serde_json::from_slice(&bytes).map_err(|_| ForgeError::Transport)
    }
    async fn policy_checks(
        &self,
        repo: &RepoRef,
        credential: &Admitted,
        project: &str,
        number: u64,
        draft: bool,
    ) -> Result<Vec<super::super::v1_wire::Check>, ForgeError> {
        let mut checks = Vec::new();
        for skip in (0..1000).step_by(100) {
            let query = [
                (
                    "artifactId",
                    format!("vstfs:///CodeReview/CodeReviewId/{project}/{number}"),
                ),
                ("$top", "100".to_owned()),
                ("$skip", skip.to_string()),
            ];
            let page = self
                .read_json(repo, credential, "/_apis/policy/evaluations", &query, true)
                .await?;
            let rows = page
                .get("value")
                .and_then(Value::as_array)
                .ok_or(ForgeError::Transport)?;
            checks.extend(json_checks::decode(rows, draft)?);
            if rows.len() < 100 {
                checks.sort_by_key(|c| c.status != "failure" && c.status != "cancelled");
                return Ok(checks);
            }
        }
        Err(ForgeError::Transport)
    }
    pub(super) async fn get_summary(
        &self,
        repo: &RepoRef,
        credential: &Admitted,
        number: u64,
    ) -> Result<ChangeRequest, ForgeError> {
        let path = format!(
            "/_apis/git/repositories/{}/pullRequests/{number}",
            repo_ref::encode_segment(&repo.repository)
        );
        let raw = self.read_json(repo, credential, &path, &[], false).await?;
        let mut pr = json_pr::decode(&raw, repo, number, false)?;
        if let Some(project) = raw
            .pointer("/repository/project/id")
            .and_then(Value::as_str)
        {
            if let Ok(checks) = self
                .policy_checks(
                    repo,
                    credential,
                    project,
                    number,
                    pr.is_draft.unwrap_or(false),
                )
                .await
            {
                pr.checks_state = if checks
                    .iter()
                    .any(|c| c.status == "failure" || c.status == "cancelled")
                {
                    Some("failing".to_owned())
                } else if checks
                    .iter()
                    .any(|c| c.status == "pending" || c.status == "action-required")
                {
                    Some("pending".to_owned())
                } else if checks.iter().any(|c| c.status == "success") {
                    Some("passing".to_owned())
                } else {
                    None
                };
            }
        }
        Ok(pr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::providers::v1_wire::replay_support::admitted_from;
    use crate::forge::native::{
        NativeContext,
        replay::{Exchange, ReplayServer},
    };
    use serde_json::json;

    #[tokio::test]
    async fn reads_summary_from_admitted_repository() {
        let server = ReplayServer::start(vec![Exchange::new("GET", "/collection/project/_apis/git/repositories/repo/pullRequests/7?api-version=7.1", 200)
            .expect_header("authorization", "Basic OnRva2Vu")
            .header("content-type", "application/json")
            .json(json!({"pullRequestId":7,"title":"Fix","sourceRefName":"refs/heads/work","targetRefName":"refs/heads/main","creationDate":"2026-01-01T00:00:00Z","repository":{"name":"repo","project":{"name":"project"},"webUrl":"{{origin}}/collection/project/_git/repo"}}))], "token").await;
        let host = server.origin().strip_prefix("http://").unwrap();
        let credential = admitted_from(&json!({"credential":{"provider":"azure-devops","origin":server.origin(),"value":"token"}})).unwrap();
        let params = json!({"host":host,"repository":"collection/project/_git/repo","number":7});
        let mut context = NativeContext::default();
        context.http.system_proxy = false;
        let provider = AzureDevOps::new(&context);
        let repo = repo_ref::admitted(&params, &credential).unwrap();
        let result = provider.get_summary(&repo, &credential, 7).await.unwrap();
        assert_eq!(result.number, 7);
        assert_eq!(result.head_branch, "work");
        server.finish().unwrap();
    }
}
