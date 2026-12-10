//! `pr.checkout_info` using GitHub's pull head ref.

use super::transport::{Ctx, fixed_failure};
use super::{core, mapping};
use crate::forge::ForgeError;
use serde_json::{Value, json};

pub(crate) async fn rpc_checkout_info(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = mapping::key(params)?;
    let detail = core::change_request(cx, key.host, key.repository, key.number)
        .await
        .map_err(|error| fixed_failure(&error))?;
    if detail.number != key.number {
        return Err(ForgeError::Transport);
    }
    let head = detail.head_repository_name_with_owner.as_deref();
    if detail.is_cross_repository && head.is_some_and(|h| h.eq_ignore_ascii_case(key.repository)) {
        return Err(ForgeError::Transport);
    }
    let cross =
        detail.is_cross_repository || head.is_some_and(|h| !h.eq_ignore_ascii_case(key.repository));
    Ok(
        json!({"number":detail.number,"title":detail.title,"url":detail.url,"baseBranch":detail.base_branch,
        "headBranch":detail.head_branch,"headSha":detail.head_sha,"headRepositoryNameWithOwner":if cross { head } else { None },
        "isCrossRepository":cross,"headRef":format!("refs/pull/{}/head",key.number),"headRepositoryCloneUrl":null}),
    )
}

#[cfg(test)]
#[path = "checkout_tests.rs"]
mod tests;
