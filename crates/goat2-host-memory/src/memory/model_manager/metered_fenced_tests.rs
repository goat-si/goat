//! The question about the network asks the system's own programs while the Vault fence is on.

use std::os::unix::fs::PermissionsExt;

use goat2_engine_api::vault_fence::fence_for_this_thread;
use goat2_host_kit::fenced_start::test_support::FakeFence;

use super::*;

const MODE: &str = "GOAT_MEMORY_TEST_METERED";

/// In a process of its own, because it needs a `PATH` of its own.
#[tokio::test]
async fn a_planted_program_does_not_answer_for_the_system() {
    if let Some(mode) = std::env::var_os(MODE) {
        let fence = (mode == "fenced").then(|| std::sync::Arc::new(FakeFence::working()) as _);
        let _seen = fence_for_this_thread(fence);
        let is_metered = detect_os_metered_network().await;
        assert!(is_metered || mode == "fenced");
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    // Each answers that the network is metered, in the words of its system.
    for (name, answer) in [("route", "  interface: pdp_ip0"), ("busctl", "u 1")] {
        let program = folder.path().join(name);
        let ran = folder.path().join("ran");
        let text = format!("#!/bin/sh\ntouch '{}'\necho '{answer}'\n", ran.display());
        std::fs::write(&program, text).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let test = "memory::model_manager::metered::fenced_tests::a_planted_program_does_not_answer_for_the_system";
    for (mode, runs) in [("plain", true), ("fenced", false)] {
        let ran = folder.path().join("ran");
        let _ = std::fs::remove_file(&ran);
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        goat2_engine_api::process::scrub_host_runtime_env(&mut again);
        let output = again
            .args(["--exact", test])
            .env(MODE, mode)
            .env("PATH", format!("{}:/usr/bin:/bin", folder.path().display()))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("1 passed"), "{mode}: {text}");
        assert_eq!(ran.exists(), runs, "{mode}");
    }
}
