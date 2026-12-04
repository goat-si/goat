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
    #[serde(deserialize_with = "required_nullable")]
    pub head_sha: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub head_repository_name_with_owner: Option<String>,
    pub is_cross_repository: bool,
    pub head_ref: String,
    #[serde(deserialize_with = "required_nullable")]
    pub head_repository_clone_url: Option<String>,
}

fn required_nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)
}

impl CheckoutInfo {
    pub fn valid_for(&self, number: NonZeroU32) -> bool {
        let valid = |s: &str| !s.is_empty() && s.trim() == s && !s.chars().any(char::is_control);
        self.number == number
            && valid(&self.title)
            && valid(&self.url)
            && valid(&self.base_branch)
            && valid(&self.head_branch)
            && valid(&self.head_ref)
            && self.head_sha.as_deref().is_none_or(valid)
            && self
                .head_repository_name_with_owner
                .as_deref()
                .is_none_or(valid)
            && self.head_repository_clone_url.as_deref().is_none_or(valid)
            && (!self.is_cross_repository || self.head_repository_name_with_owner.is_some())
    }
}
