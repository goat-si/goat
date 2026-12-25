//! While the Vault fence is on, no program of these providers starts.
#![cfg(unix)]

use goat2_engine_acp::process::{ChildProcess, Launch};
use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};

#[tokio::test]
async fn nothing_starts_beside_the_fence() {
    let start = || ChildProcess::spawn(&Launch::new("/bin/echo"));
    {
        let _none = fence_for_this_thread(None);
        let mut child = start().unwrap();
        assert!(child.wait().await.unwrap().success());
    }
    {
        // A machine that cannot fence holds nobody back, so everything starts there as without the setting.
        let mut fence = FixedFence::new(FenceDecision::Plain);
        fence.holds_back = false;
        let _seen = fence_for_this_thread(fence.shared());
        assert!(start().is_ok());
    }
    let _seen = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let error = start().err().unwrap().to_string();
    assert!(error.contains("Vault fence"), "{error}");
}
