//! Whether the host trusts a workspace. The policy lives in the host, above this crate, so the host
//! hands it in ([crate::LaunchOptions::workspace_trust]).

use std::path::Path;
use std::sync::Arc;

/// The host's answer for a path. A driver without one treats project content it was never allowed to
/// read before as untrusted.
#[derive(Clone)]
pub struct WorkspaceTrust(Arc<dyn Fn(&Path) -> bool + Send + Sync>);

impl WorkspaceTrust {
    /// `trusted` answers true when project content below the path may be used. It can touch the disk.
    pub fn new(trusted: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(trusted))
    }

    pub fn is_trusted(&self, path: &Path) -> bool {
        (self.0)(path)
    }
}

impl std::fmt::Debug for WorkspaceTrust {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WorkspaceTrust")
    }
}
