//! Whether the host trusts a workspace. The policy lives in the host, above this crate, so the host
//! hands it in ([crate::CodexEngineOptions::workspace_trust]).

use std::path::Path;
use std::sync::Arc;

/// The host's answer for a path. Without one, no skill of a workspace is listed.
#[derive(Clone)]
pub struct WorkspaceTrust(Arc<dyn Fn(&Path) -> bool + Send + Sync>);

impl WorkspaceTrust {
    /// `trusted` answers true when project content below the path may be used. It can touch the disk.
    pub fn new(trusted: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(trusted))
    }

    pub(crate) fn is_trusted(&self, path: &Path) -> bool {
        (self.0)(path)
    }
}
