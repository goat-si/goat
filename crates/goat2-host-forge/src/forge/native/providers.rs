//! Native provider registration. Each provider lane owns exactly one file below and returns its
//! backend from `build`; this table and the router stay untouched. A provider whose `build`
//! returns `None` has no native backend yet: selecting it in `GOAT2_FORGE_NATIVE` refuses its calls.

use std::sync::Arc;

use super::{NativeContext, NativeForgeBackend, NativeProvider};

mod azure_devops;
mod bitbucket;
mod cursor_origin;
mod forgejo;
mod gitcafe;
mod github;
mod gitlab;
mod shared;
mod v1_bridge;
// Shared by the Azure DevOps and Bitbucket backends (Track B Step 4 lane).
mod v1_wire;

pub(super) fn build(
    provider: NativeProvider,
    context: &NativeContext,
) -> Option<Arc<dyn NativeForgeBackend>> {
    match provider {
        NativeProvider::Github => github::build(context),
        NativeProvider::Gitlab => gitlab::build(context),
        NativeProvider::AzureDevops => azure_devops::build(context),
        NativeProvider::Bitbucket => bitbucket::build(context),
        NativeProvider::Forgejo => forgejo::build(context),
        NativeProvider::Gitcafe => gitcafe::build(context),
        NativeProvider::CursorOrigin => cursor_origin::build(context),
    }
}

#[cfg(test)]
pub(super) fn github_test_backend(origin: &str) -> Arc<dyn NativeForgeBackend> {
    Arc::new(github::testkit::backend(origin, None))
}
