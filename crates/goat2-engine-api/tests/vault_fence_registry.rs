//! The process-wide registry of the Vault fence. This is one test in a program of its own, because the registry answers
//! every thread.

use std::path::Path;
use std::sync::Arc;

use goat2_engine_api::vault_fence::{
    FenceDecision, FenceRequest, FenceScope, FolderList, HostFence, clear, decide, denied_ports,
    folders, install, installed,
};

struct Fence(FenceRequest);

impl HostFence for Fence {
    fn decide(&self, _scope: FenceScope<'_>) -> FenceDecision {
        FenceDecision::Fenced(self.0.attempt())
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
    clear();
    assert_eq!(decide(FenceScope::Startup), FenceDecision::Plain);
    assert!(folders().is_none() && denied_ports().is_empty());
}
