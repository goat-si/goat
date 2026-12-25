//! The process-wide registry of the Vault fence. This is one test in a program of its own, because the registry answers
//! every thread.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_engine_api::vault_fence::{
    AccountChange, FenceDecision, FenceRequest, FenceScope, FolderList, HostFence, InstallHold,
    PrivateFolder, ProgramRefusal, SignInCheck, UnfencedStart, clear, decide, denied_ports,
    folders, install, installed, is_fenced,
};

struct Fence(FenceRequest);

impl HostFence for Fence {
    fn decide(&self, _scope: FenceScope<'_>) -> FenceDecision {
        FenceDecision::Fenced(self.0.attempt())
    }
    fn holds_back(&self) -> bool {
        true
    }

    fn folders(&self) -> FolderList {
        FolderList::default()
    }
    fn denied_ports(&self) -> Vec<u16> {
        vec![4949]
    }
    fn agent_writable(&self, _program: &Path) -> bool {
        true
    }
    fn unfenced_start(
        &self,
        _program: &Path,
        _arguments: &[PathBuf],
    ) -> Result<Option<UnfencedStart>, ProgramRefusal> {
        Ok(None)
    }
    fn sign_in_check(
        &self,
        _program: &Path,
        _arguments: &[PathBuf],
    ) -> Result<Option<SignInCheck>, ProgramRefusal> {
        Ok(None)
    }
    fn private_folder(&self) -> std::io::Result<Option<PrivateFolder>> {
        Ok(None)
    }
    fn claim_account(
        &self,
        _homes: &[PathBuf],
        _settings: &[PathBuf],
    ) -> Result<(), ProgramRefusal> {
        Ok(())
    }

    fn account_refusal(&self, _account: &str) -> Option<ProgramRefusal> {
        None
    }
    fn accounts_changed(&self, _change: &AccountChange) -> Vec<ProgramRefusal> {
        Vec::new()
    }
    fn hold_for_install(&self) -> Option<InstallHold> {
        Some(InstallHold::new(()))
    }
    fn program_updated(&self, _name: &str, _written: &Path) -> Result<(), ProgramRefusal> {
        Ok(())
    }
    fn program_installed(&self, _name: &str, _written: &Path) -> Result<(), ProgramRefusal> {
        Ok(())
    }
    fn is_fenced(&self, _thread: &str) -> bool {
        true
    }
}

#[test]
fn an_installed_fence_answers_every_thread_until_it_is_cleared() {
    assert!(installed().is_none());
    let request = FenceRequest::new("/opt/goat/goat2-sandbox-exec", &b"{}"[..]);
    install(Arc::new(Fence(request.clone())));
    let answers = std::thread::spawn(|| (decide(FenceScope::Startup), denied_ports(), folders()));
    let expected = (
        FenceDecision::Fenced(request),
        vec![4949],
        Some(FolderList::default()),
    );
    assert_eq!(answers.join().unwrap(), expected);
    assert!(std::thread::spawn(|| is_fenced("t1")).join().unwrap());
    clear();
    assert!(!is_fenced("t1"));
    assert_eq!(decide(FenceScope::Startup), FenceDecision::Plain);
    assert!(folders().is_none() && denied_ports().is_empty());
}
