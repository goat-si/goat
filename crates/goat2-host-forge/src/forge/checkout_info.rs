//! Checkout-only provider response; v1 GitManager.ts:2420-2474.
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckoutInfo {
    pub number: NonZeroU32,
    pub title: String,
    pub url: String,
    pub base_branch: String,
    pub head_branch: String,
    pub head_sha: Option<String>,
    pub head_repository_name_with_owner: Option<String>,
    pub is_cross_repository: bool,
    pub head_ref: String,
    pub head_repository_clone_url: Option<String>,
}
