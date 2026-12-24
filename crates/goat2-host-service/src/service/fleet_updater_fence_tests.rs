//! Updates of provider programs while the Vault fence is on.

use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};

use super::*;

/// Agents wait until the installer is done, and then the fence hears which program GOAT wrote.
#[tokio::test]
async fn an_update_holds_agents_back_and_tells_the_fence_what_it_wrote() {
    let m = Machine::new();
    let gate: &'static Path = Box::leak(m.root.join("let-it-finish").into_boxed_path());
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::BumpAfter("1.5.24", gate));
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let fence = FixedFence::new(FenceDecision::Plain);
    let (updated, held) = (fence.updated.clone(), fence.held.clone());
    let _on = fence_for_this_thread(fence.shared());
    // The fence, the test, and an install.
    let is_held = || Arc::strong_count(&held) > 2;
    let target = local();
    let update = live.apply_runtime_update(&target, entry(&rows, "agy"));
    let watch = async {
        while !m.changes().contains("agy update") {
            // discipline-allow: test-fixed-sleep bounded by the installer, which ends on its own after 30 s
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(is_held(), "agents could start");
        assert!(updated.lock().unwrap().is_empty());
        std::fs::write(gate, "").unwrap();
    };
    let (outcome, ()) = tokio::join!(update, watch);
    assert_eq!(outcome.unwrap().status, FleetApplyItemStatus::Updated);
    assert_eq!(*updated.lock().unwrap(), [("agy".to_owned(), agy)]);
    assert!(!is_held());
}

/// GOAT stops waiting, and the installer goes on writing.
#[tokio::test]
async fn agents_wait_for_an_installer_that_goat_no_longer_waits_for() {
    let m = Machine::new();
    let gate: &'static Path = Box::leak(m.root.join("let-it-finish").into_boxed_path());
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::BumpAfter("1.5.24", gate));
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m)
        .await
        .with_update_wait(Duration::from_millis(500));
    let rows = rows(&live).await;
    let fence = FixedFence::new(FenceDecision::Plain);
    let held = fence.held.clone();
    let _on = fence_for_this_thread(fence.shared());
    let row = entry(&rows, "agy");
    let error = live.apply_runtime_update(&local(), row).await.unwrap_err();
    assert!(error.contains("still running"), "{error}");
    assert_eq!(Arc::strong_count(&held), 3, "the installer still writes");
    std::fs::write(gate, "").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while Arc::strong_count(&held) > 2 {
        // discipline-allow: test-wall-clock the bound of this poll
        assert!(std::time::Instant::now() < deadline, "it never let go");
        // discipline-allow: test-fixed-sleep bounded poll for the installer's own end
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn an_update_that_fails_or_cannot_begin_changes_nothing_for_agents() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::Nothing);
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let row = entry(&rows, "agy");
    let mut fence = FixedFence::new(FenceDecision::Plain);
    let (updated, held) = (fence.updated.clone(), fence.held.clone());
    {
        fence.is_busy = true;
        let _on = fence_for_this_thread(fence.shared());
        let error = live.apply_runtime_update(&local(), row).await.unwrap_err();
        assert!(
            error.contains("still running behind the Vault fence"),
            "{error}"
        );
        assert_eq!(m.changes(), "", "the installer did not start");
    }
    let mut fence = FixedFence::new(FenceDecision::Plain);
    (fence.updated, fence.held) = (updated.clone(), held.clone());
    let _on = fence_for_this_thread(fence.shared());
    let error = live.apply_runtime_update(&local(), row).await.unwrap_err();
    assert!(error.contains("still reports"), "{error}");
    assert_eq!(m.changes(), "agy update\n");
    assert_eq!(Arc::strong_count(&held), 2);
    assert!(updated.lock().unwrap().is_empty());
}
