//! A fence and a launcher for tests, here and in the crates that ask the fence.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::{
    AccountChange, FenceDecision, FenceScope, FolderList, HostFence, InstallHold, PrivateFolder,
    ProgramRefusal, SignInCheck, UnfencedStart,
};

/// Gives the same answers every time and treats `writable` as the only folder agents can change. Only the thread
/// `fenced` has a session.
pub struct FixedFence {
    pub decision: FenceDecision,
    pub ports: Vec<u16>,
    pub writable: PathBuf,
    /// False for a machine that cannot fence.
    pub holds_back: bool,
    /// The programs GOAT said it updated.
    pub updated: Arc<Mutex<Vec<(String, PathBuf)>>>,
    /// Something runs behind it, so no install begins.
    pub is_busy: bool,
    /// Counted twice for as long as an install holds agents back.
    pub held: Arc<()>,
    /// Where it makes private folders. None = it makes none, as on a machine that cannot fence.
    pub private: Option<PathBuf>,
    /// None = one hidden folder that is not there.
    pub folders: Option<FolderList>,
}

impl FixedFence {
    pub fn new(decision: FenceDecision) -> Self {
        Self {
            decision,
            ports: vec![4949],
            writable: "/nonexistent".into(),
            holds_back: true,
            updated: Arc::default(),
            is_busy: false,
            held: Arc::default(),
            private: None,
            folders: None,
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

    fn holds_back(&self) -> bool {
        self.holds_back
    }

    fn folders(&self) -> FolderList {
        self.folders.clone().unwrap_or_else(|| FolderList {
            private: vec!["/home/me/.goat2".into()],
            ..FolderList::default()
        })
    }

    fn denied_ports(&self) -> Vec<u16> {
        self.ports.clone()
    }

    fn agent_writable(&self, program: &Path) -> bool {
        program.starts_with(&self.writable)
    }

    fn unfenced_start(
        &self,
        program: &Path,
        arguments: &[PathBuf],
    ) -> Result<Option<UnfencedStart>, ProgramRefusal> {
        let mut all = arguments.iter().map(PathBuf::as_path).chain([program]);
        if let Some(program) = all.find(|path| self.agent_writable(path)) {
            let program = program.to_path_buf();
            return Err(ProgramRefusal::AgentsRunning { program });
        }
        let program = program.to_path_buf();
        let args = Vec::new();
        Ok(Some(UnfencedStart { program, args }))
    }

    fn sign_in_check(
        &self,
        program: &Path,
        arguments: &[PathBuf],
    ) -> Result<Option<SignInCheck>, ProgramRefusal> {
        let folder = PathBuf::from("/nonexistent/check");
        let start = self.unfenced_start(program, arguments)?;
        Ok(start.map(|start| SignInCheck::new(start, "/usr/bin".into(), folder)))
    }

    fn private_folder(&self) -> std::io::Result<Option<PrivateFolder>> {
        let Some(parent) = &self.private else {
            return Ok(None);
        };
        let folder = parent.join(uuid::Uuid::new_v4().simple().to_string());
        std::fs::create_dir(&folder)?;
        Ok(Some(PrivateFolder::new(folder)))
    }

    fn claim_account(&self, homes: &[PathBuf], settings: &[PathBuf]) -> Result<(), ProgramRefusal> {
        let program = (homes.iter().chain(settings)).find(|path| self.agent_writable(path));
        match program.cloned() {
            Some(program) => Err(ProgramRefusal::AgentsRunning { program }),
            None => Ok(()),
        }
    }

    fn account_refusal(&self, account: &str) -> Option<ProgramRefusal> {
        (account == "refused").then(|| ProgramRefusal::Account {
            account: account.to_owned(),
            reason: "its command (commandPath) is not a full path".to_owned(),
        })
    }

    fn accounts_changed(&self, _change: &AccountChange) -> Vec<ProgramRefusal> {
        Vec::new()
    }

    fn hold_for_install(&self) -> Option<InstallHold> {
        (!self.is_busy).then(|| InstallHold::new(self.held.clone()))
    }

    fn program_updated(&self, name: &str, written: &Path) -> Result<(), ProgramRefusal> {
        let mut updated = (self.updated.lock()).unwrap_or_else(PoisonError::into_inner);
        updated.push((name.to_owned(), written.to_path_buf()));
        Ok(())
    }

    fn program_installed(&self, _name: &str, written: &Path) -> Result<(), ProgramRefusal> {
        self.unfenced_start(written, &[]).map(drop)
    }

    fn is_fenced(&self, thread: &str) -> bool {
        thread == "fenced"
    }
}

/// Writes a shell script that can be started. Under the spawn lock, because a child started at the same moment would
/// hold the file open for writing, and Linux then refuses to run it.
#[cfg(all(test, unix))]
pub(super) fn write_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    crate::spawn_guard::create_locked(|| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
}
