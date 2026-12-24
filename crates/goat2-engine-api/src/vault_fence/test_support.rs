//! A fence and a launcher for this module's tests.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{FenceDecision, FenceScope, FolderList, HostFence};

/// Gives the same answers every time and treats `writable` as the only folder agents can change.
pub(super) struct FixedFence {
    pub decision: FenceDecision,
    pub ports: Vec<u16>,
    pub writable: PathBuf,
}

impl FixedFence {
    pub fn new(decision: FenceDecision) -> Self {
        Self {
            decision,
            ports: vec![4949],
            writable: "/nonexistent".into(),
        }
    }

    pub fn shared(self) -> Option<Arc<dyn HostFence>> {
        Some(Arc::new(self))
    }
}

impl HostFence for FixedFence {
    fn decide(&self, _scope: FenceScope<'_>) -> FenceDecision {
        self.decision.clone()
    }

    fn folders(&self) -> FolderList {
        FolderList {
            private: vec!["/home/me/.goat2".into()],
            ..FolderList::default()
        }
    }

    fn denied_ports(&self) -> Vec<u16> {
        self.ports.clone()
    }

    fn agent_writable(&self, program: &Path) -> bool {
        program.starts_with(&self.writable)
    }
}

/// Writes a shell script that can be started. Under the spawn lock, because a child started at the same moment would
/// hold the file open for writing, and Linux then refuses to run it.
#[cfg(unix)]
pub(super) fn write_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    crate::spawn_guard::create_locked(|| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
}
