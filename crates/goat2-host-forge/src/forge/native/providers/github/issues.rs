//! `issue.get`, `issue.comments`, `issue.search` (helper `getIssue`, `getIssueComments`, `searchIssues`, `github-issue.ts`).
//!
//! Owner: GitHub lane worker W3. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_issue_get(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}

pub(crate) async fn rpc_issue_comments(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}

pub(crate) async fn rpc_issue_search(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
