//! One pull request a bot can watch, on a fake forge.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::PullRequestSummary;
use goat2_host::forge::protocol::{PullRequestActivity, PullRequestDetail};
use goat2_host::forge::{ForgeBackend, ForgeBackendError, PullRequestRef};
use serde_json::json;

pub const URL: &str = "https://github.com/acme/repo/pull/7";

pub struct Prs {
    detail: PullRequestDetail,
    activity: Mutex<PullRequestActivity>,
}

impl Prs {
    pub fn new() -> Arc<Self> {
        let detail = json!({
            "summary": {
                "host": "github.com", "repository": "acme/repo", "number": 7, "url": URL, "state": "open",
                "title": "Prices", "headBranch": "work", "baseBranch": "main", "isDraft": false,
                "updatedAt": null, "syncedAt": "now"
            },
            "headSha": "abc",
            "checks": [{"name": "test", "status": "success", "description": null, "url": null, "required": true}]
        });
        let activity = json!({
            "comments": [], "commentsTruncated": false, "reviewThreadsTruncated": false, "viewer": "agent",
            "checkRuns": []
        });
        Arc::new(Self {
            detail: serde_json::from_value(detail).unwrap(),
            activity: Mutex::new(serde_json::from_value(activity).unwrap()),
        })
    }

    /// A reviewer writes `body`.
    pub fn comment(&self, body: &str) {
        let mut activity = self.activity.lock().unwrap();
        let n = activity.comments.len();
        let remark = json!({
            "id": format!("c{n}"), "kind": "issue-comment",
            "author": {"login": "reviewer", "name": null, "avatarUrl": null, "isBot": false},
            "body": body, "createdAt": format!("2099-01-01T00:00:0{n}Z"), "editedAt": null, "url": null, "path": null,
            "reviewState": null
        });
        activity
            .comments
            .push(serde_json::from_value(remark).unwrap());
    }
}

#[async_trait]
impl ForgeBackend for Prs {
    async fn read_pull_request(
        &self,
        _: &PullRequestRef,
    ) -> Result<PullRequestSummary, ForgeBackendError> {
        Ok(self.detail.summary.clone())
    }

    async fn read_detail(
        &self,
        _: &PullRequestRef,
    ) -> Result<PullRequestDetail, ForgeBackendError> {
        Ok(self.detail.clone())
    }

    async fn read_activity(
        &self,
        _: &PullRequestRef,
    ) -> Result<PullRequestActivity, ForgeBackendError> {
        Ok(self.activity.lock().unwrap().clone())
    }
}
