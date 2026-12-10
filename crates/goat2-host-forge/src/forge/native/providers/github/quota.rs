//! `quota.spend` (helper `spendReport`): this credential's spend from the request policy.
//!
//! Owner: GitHub lane worker W5. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_quota_spend(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    if params
        .as_object()
        .is_none_or(|o| o.keys().any(|k| k != "pauses"))
    {
        return Err(ForgeError::Transport);
    }
    Ok(cx.shared.policy.spend(&cx.host, cx.scope(), cx.now()))
}

#[cfg(test)]
mod tests {
    use super::super::testkit;
    use crate::forge::native::replay::{ContractFixture, run_contract};
    use serde_json::json;

    #[tokio::test]
    async fn spend_reports_request_after_identity_read() {
        let fixture = ContractFixture::load("github/identity/rest-user.json");
        let result = run_contract(&fixture, testkit::TOKEN, |target| async move {
            let backend = testkit::backend(&target.origin, Some(testkit::GH_VERSION));
            let cx = backend.test_context(
                &testkit::identity("github.com", "octocat"),
                &target.token,
                "github.com",
            )?;
            let answer = super::super::identity::rpc_routing_identity(&cx, &target.params).await?;
            let spend = super::rpc_quota_spend(&cx, &json!({})).await?;
            assert_eq!(spend["windows"][0]["operations"][0]["restCalls"], 1);
            Ok(answer)
        })
        .await;
        assert!(result.is_ok(), "{result:?}");
    }
}
