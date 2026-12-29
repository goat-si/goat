//! [rpc::METHODS] and [policy] port `apps/forge-helper/src/drivers/github*.ts` over v1
//! `packages/v1/source-control-github` to [ForgeHttpClient] for github.com, `*.ghe.com` and
//! Enterprise Server. [testkit] replays `tests/fixtures/forge-contract/github/`.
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
