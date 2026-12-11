//! Native GitHub backend, Forge-to-Rust Track B Step 2 (GitHub lane).
//!
//! Replaces the forge helper's GitHub driver (`apps/forge-helper/src/drivers/github*.ts` over v1
//! `packages/v1/source-control-github`) when `GOAT2_FORGE_NATIVE` selects `github` or `all`. It
//! serves every helper method the driver served ([rpc::METHODS]) through [ForgeHttpClient] with
//! the helper's request policy ([policy]), for github.com, `*.ghe.com` and GitHub Enterprise
//! Server. Parity is proved by fixtures recorded from the real helper
//! (`tests/fixtures/forge-contract/github/`, replayed by [testkit]).
//!
//! [ForgeHttpClient]: crate::forge::native::ForgeHttpClient

use std::sync::Arc;

use super::super::{NativeContext, NativeForgeBackend};

mod api;
mod backend;
mod git_process;
mod identity;
mod policy;
mod rpc;
mod transport;
mod wire;

mod actions;
mod activity;
mod activity_feed;
mod activity_read;
mod capabilities;
mod checkout;
mod ci;
mod core;
mod detail;
mod detail_extras;
mod diff;
mod issue_writes;
mod issues;
mod list;
mod mapping;
mod metadata;
mod people;
mod quota;
mod repository;
mod review_writes;
mod search;
mod status;
mod summary;
mod timeline;
mod viewed;
mod watch;

#[cfg(test)]
pub(super) mod testkit;
#[cfg(test)]
#[path = "github/tests.rs"]
mod tests;

pub(super) fn build(context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    Some(Arc::new(backend::GitHubBackend::new(context)))
}
