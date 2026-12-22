//! Wave 21-R R1: the guard compares runtime and interaction mode and remembers several targets
//! (`LivePendingComposerConfigStore.swift`, `LiveThreadModels.kt`).

use super::*;

const A: &str = r#"{"modelSelection":{"instanceId":"codex","model":"gpt-a"},"runtimeMode":"full-access","interactionMode":"default"}"#;
const A_PLAN: &str = r#"{"modelSelection":{"instanceId":"codex","model":"gpt-a"},"runtimeMode":"full-access","interactionMode":"plan"}"#;
const B: &str = r#"{"modelSelection":{"instanceId":"claude","model":"opus-b"},"runtimeMode":"full-access","interactionMode":"default"}"#;
const B_PLAN: &str = r#"{"modelSelection":{"instanceId":"claude","model":"opus-b"},"runtimeMode":"full-access","interactionMode":"plan"}"#;
const C: &str = r#"{"modelSelection":{"instanceId":"antigravity","model":"gemini-c"},"runtimeMode":"full-access","interactionMode":"default"}"#;
const D: &str = r#"{"modelSelection":{"instanceId":"pi","model":"pi-d"},"runtimeMode":"full-access","interactionMode":"default"}"#;

fn seeded(baseline: &str) -> ModelSwitchGuard {
    let mut guard = ModelSwitchGuard::default();
    guard
        .reconcile_snapshot("t", baseline, Some(10), 0)
        .expect("seed");
    guard
}

fn action(
    guard: &mut ModelSwitchGuard,
    snapshot: &str,
    seq: Option<u64>,
    now_ms: i64,
) -> ModelSwitchReconcileAction {
    guard
        .reconcile_snapshot("t", snapshot, seq, now_ms)
        .expect("reconcile")
        .action
}

fn effective_model(guard: &ModelSwitchGuard) -> String {
    guard
        .effective_selection_json("t")
        .expect("effective")
        .expect("known selection")
}

#[test]
fn guard_holds_a_mode_only_switch_until_the_host_reports_the_new_mode() {
    let mut guard = seeded(A);
    let pending = guard
        .begin_switch("t", "r1", A_PLAN, None, Some(10), 1)
        .unwrap();
    assert_eq!(pending.target_interaction_mode.as_deref(), Some("plan"));
    assert_eq!(pending.target_runtime_mode.as_deref(), Some("full-access"));
    guard.confirm_switch("t", "r1", None, 2).unwrap();

    let stale = guard.reconcile_snapshot("t", A, Some(10), 3).unwrap();
    assert_eq!(
        stale.action,
        ModelSwitchReconcileAction::HoldPendingStaleBaseline
    );
    assert!(stale.snapped_back_prevented);
    assert_eq!(stale.effective_interaction_mode.as_deref(), Some("plan"));

    let echoed = guard.reconcile_snapshot("t", A_PLAN, Some(11), 4).unwrap();
    assert_eq!(
        echoed.action,
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );
    assert_eq!(echoed.effective_interaction_mode.as_deref(), Some("plan"));
    let config = guard.effective_config("t").unwrap().expect("config");
    assert_eq!(config.runtime_mode.as_deref(), Some("full-access"));
    assert_eq!(config.interaction_mode.as_deref(), Some("plan"));
    assert_eq!(
        config.selection_json,
        r#"{"instanceId":"codex","model":"gpt-a"}"#
    );
}

#[test]
fn guard_holds_split_commits_that_flush_modes_before_the_model() {
    let mut guard = seeded(A);
    guard
        .begin_switch("t", "r1", B_PLAN, None, Some(10), 1)
        .unwrap();
    guard.confirm_switch("t", "r1", None, 2).unwrap();
    assert_eq!(
        action(&mut guard, A_PLAN, Some(11), 3),
        ModelSwitchReconcileAction::HoldPendingStaleBaseline
    );
    assert!(effective_model(&guard).contains("opus-b"));
    assert_eq!(
        action(&mut guard, B_PLAN, Some(12), 4),
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );
}

#[test]
fn guard_treats_unreported_modes_as_unknown_and_reads_mode_only_changes() {
    let mut guard = seeded(A);
    guard
        .begin_switch("t", "r1", B_PLAN, None, Some(10), 1)
        .unwrap();
    // provider.switched carries only the selection.
    let echoed = guard
        .reconcile_snapshot(
            "t",
            r#"{"instanceId":"claude","model":"opus-b"}"#,
            Some(11),
            2,
        )
        .unwrap();
    assert_eq!(
        echoed.action,
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );
    assert_eq!(echoed.effective_interaction_mode.as_deref(), Some("plan"));
    // thread.changed can carry only a mode: the known selection stays.
    let modes = guard
        .reconcile_snapshot("t", r#"{"runtimeMode":"auto"}"#, Some(12), 3)
        .unwrap();
    assert_eq!(modes.action, ModelSwitchReconcileAction::AdoptSnapshot);
    assert!(modes.effective_selection_json.contains("opus-b"));
    assert_eq!(modes.effective_runtime_mode.as_deref(), Some("auto"));
    assert_eq!(modes.effective_interaction_mode.as_deref(), Some("plan"));
    // Nothing known yet: a mode alone cannot name a model.
    assert!(matches!(
        ModelSwitchGuard::default().reconcile_snapshot(
            "t",
            r#"{"runtimeMode":"auto"}"#,
            Some(1),
            1
        ),
        Err(ThreadControlError::InvalidInput { .. })
    ));
}

#[test]
fn guard_normalizes_mode_labels() {
    let mut guard = seeded(A);
    let pending = guard
        .begin_switch(
            "t",
            "r1",
            r#"{"instanceId":"codex","model":"gpt-a","runtimeMode":"Supervised","interactionMode":"Code"}"#,
            None,
            Some(10),
            1,
        )
        .unwrap();
    assert_eq!(
        pending.target_runtime_mode.as_deref(),
        Some("approval-required")
    );
    assert_eq!(pending.target_interaction_mode.as_deref(), Some("default"));
}

#[test]
fn guard_remembers_replaced_targets_after_the_newest_switch_is_confirmed() {
    let mut guard = seeded(A);
    for (id, target, now) in [("r1", B, 1), ("r2", C, 2), ("r3", D, 3)] {
        guard
            .begin_switch("t", id, target, None, Some(10), now)
            .unwrap();
    }
    guard.confirm_switch("t", "r3", None, 4).unwrap();
    for (snapshot, seq) in [(B, 11), (C, 12)] {
        let held = guard
            .reconcile_snapshot("t", snapshot, Some(seq), 5)
            .unwrap();
        assert_eq!(
            held.action,
            ModelSwitchReconcileAction::HoldPendingSupersededTarget
        );
        assert!(held.snapped_back_prevented);
        assert!(held.effective_selection_json.contains("pi-d"));
    }
    assert_eq!(
        action(&mut guard, D, Some(13), 6),
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );
}

#[test]
fn guard_caps_remembered_targets_and_still_times_out() {
    let mut guard = seeded(A);
    let target = |n: usize| format!(r#"{{"instanceId":"codex","model":"m-{n}"}}"#);
    for n in 0..=MAX_REMEMBERED_SWITCH_TARGETS + 1 {
        guard
            .begin_switch("t", &format!("r{n}"), &target(n), None, Some(10), 1)
            .unwrap();
    }
    let last = MAX_REMEMBERED_SWITCH_TARGETS + 1;
    guard
        .confirm_switch("t", &format!("r{last}"), None, 2)
        .unwrap();
    assert_eq!(
        action(&mut guard, &target(1), Some(11), 3),
        ModelSwitchReconcileAction::HoldPendingSupersededTarget
    );
    // A remembered target must not hold past the echo timeout.
    let mut timed = guard.clone();
    assert_eq!(
        action(
            &mut timed,
            &target(1),
            Some(12),
            2 + DEFAULT_ECHO_TIMEOUT_MS
        ),
        ModelSwitchReconcileAction::ExpiredAdoptSnapshot
    );
    // The oldest target (m-0) fell out of the list, so it counts as an external change.
    assert_eq!(
        action(&mut guard, &target(0), Some(12), 4),
        ModelSwitchReconcileAction::SupersededByExternalSnapshot
    );
}

#[test]
fn guard_returning_to_the_baseline_needs_a_snapshot_newer_than_the_switch() {
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard.begin_switch("t", "r2", A, None, Some(10), 2).unwrap();
    // Duplicate pre-write card of A is not the echo of r2.
    assert_eq!(
        action(&mut guard, A, Some(10), 3),
        ModelSwitchReconcileAction::HoldPendingStaleBaseline
    );
    let confirmed = guard.confirm_switch("t", "r2", None, 4).unwrap();
    assert_eq!(confirmed.outcome, SwitchConfirmOutcome::AwaitingHostEcho);
    assert_eq!(
        action(&mut guard, B, Some(11), 5),
        ModelSwitchReconcileAction::HoldPendingSupersededTarget
    );
    assert!(effective_model(&guard).contains("gpt-a"));
    assert_eq!(
        action(&mut guard, A, Some(12), 6),
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );
}

#[test]
fn guard_failure_restores_the_replaced_switch_that_can_still_land() {
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard.begin_switch("t", "r2", C, None, Some(10), 2).unwrap();
    assert_eq!(
        guard
            .confirm_switch("t", "r1", Some(11), 3)
            .unwrap()
            .outcome,
        SwitchConfirmOutcome::StaleRequestIgnored
    );
    let failed = guard.fail_switch("t", "r2", Some("refused")).unwrap();
    assert_eq!(failed.outcome, SwitchFailOutcome::RolledBack);
    let restored = failed.pending.expect("r1 is pending again");
    assert_eq!(restored.request_id, "r1");
    assert_eq!(restored.phase, PendingSwitchPhase::AwaitingEcho);
    assert_eq!(restored.min_confirm_seq, Some(11));
    assert!(effective_model(&guard).contains("opus-b"));

    // A replaced switch that already failed is not restored.
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard.begin_switch("t", "r2", C, None, Some(10), 2).unwrap();
    guard.fail_switch("t", "r1", None).unwrap();
    let failed = guard.fail_switch("t", "r2", None).unwrap();
    assert!(failed.pending.is_none());
    assert!(effective_model(&guard).contains("gpt-a"));
}

#[test]
fn guard_learns_a_cold_baseline_from_the_first_snapshot() {
    // In flight: the first card becomes the baseline.
    let mut guard = ModelSwitchGuard::default();
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    assert_eq!(
        action(&mut guard, A, Some(10), 2),
        ModelSwitchReconcileAction::HoldPendingInFlight
    );
    guard.confirm_switch("t", "r1", None, 3).unwrap();
    assert_eq!(
        action(&mut guard, A, Some(10), 4),
        ModelSwitchReconcileAction::HoldPendingStaleBaseline
    );

    // After the confirm: only a card from before the write may become the baseline.
    let mut guard = ModelSwitchGuard::default();
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard.confirm_switch("t", "r1", None, 2).unwrap();
    assert_eq!(
        action(&mut guard, A, Some(10), 3),
        ModelSwitchReconcileAction::HoldPendingStaleBaseline
    );
    assert_eq!(
        action(&mut guard, C, Some(11), 4),
        ModelSwitchReconcileAction::SupersededByExternalSnapshot
    );
}

#[test]
fn guard_does_not_confirm_a_mode_switch_from_a_card_without_modes() {
    let mut guard = seeded(A);
    guard
        .begin_switch("t", "r1", A_PLAN, None, Some(10), 1)
        .unwrap();
    let bare = r#"{"instanceId":"codex","model":"gpt-a"}"#;
    let held = guard.reconcile_snapshot("t", bare, Some(10), 2).unwrap();
    assert_eq!(
        held.action,
        ModelSwitchReconcileAction::HoldPendingStaleBaseline
    );
    assert_eq!(held.effective_interaction_mode.as_deref(), Some("plan"));
    assert!(held.pending.is_some());
}

#[test]
fn guard_reads_a_card_without_an_interaction_mode_as_the_default_mode() {
    let card = r#"{"providerInstanceId":"codex","modelSelection":{"instanceId":"codex","model":"gpt-a"},"runtimeMode":"full-access","cwd":"/w"}"#;
    let mut guard = seeded(card);
    let config = guard.effective_config("t").unwrap().expect("config");
    assert_eq!(config.interaction_mode.as_deref(), Some("default"));
    guard
        .begin_switch("t", "r1", A_PLAN, None, Some(10), 1)
        .unwrap();
    guard.confirm_switch("t", "r1", None, 2).unwrap();
    // Another client puts the thread back on defaults after our write was echoed.
    guard.reconcile_snapshot("t", A_PLAN, Some(11), 3).unwrap();
    let adopted = guard.reconcile_snapshot("t", card, Some(12), 4).unwrap();
    assert_eq!(adopted.action, ModelSwitchReconcileAction::AdoptSnapshot);
    assert_eq!(
        adopted.effective_interaction_mode.as_deref(),
        Some("default")
    );
}

#[test]
fn guard_expiry_shows_a_held_external_change_without_another_card() {
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard.begin_switch("t", "r2", C, None, Some(10), 2).unwrap();
    guard.confirm_switch("t", "r2", None, 10).unwrap();
    // B may be the late card of r1 or a real change by another client.
    assert_eq!(
        action(&mut guard, B, Some(13), 11),
        ModelSwitchReconcileAction::HoldPendingSupersededTarget
    );
    assert!(
        guard
            .expire_switch("t", 9 + DEFAULT_ECHO_TIMEOUT_MS)
            .unwrap()
            .is_none()
    );
    let expired = guard
        .expire_switch("t", 10 + DEFAULT_ECHO_TIMEOUT_MS)
        .unwrap()
        .expect("expired");
    assert_eq!(
        expired.action,
        ModelSwitchReconcileAction::ExpiredAdoptSnapshot
    );
    assert!(expired.effective_selection_json.contains("opus-b"));
    assert!(expired.pending.is_none());
    assert!(guard.expire_switch("t", i64::MAX).unwrap().is_none());
    assert!(guard.expire_switch("other", 1).unwrap().is_none());
}

#[test]
fn guard_expiry_keeps_a_confirmed_target_the_host_never_contradicted() {
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard.confirm_switch("t", "r1", None, 2).unwrap();
    assert_eq!(
        action(&mut guard, A, Some(10), 3),
        ModelSwitchReconcileAction::HoldPendingStaleBaseline
    );
    let expired = guard.expire_switch("t", i64::MAX).unwrap().expect("ended");
    assert!(expired.effective_selection_json.contains("opus-b"));

    // Without a confirm the write may never have reached the host.
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    let expired = guard.expire_switch("t", i64::MAX).unwrap().expect("ended");
    assert!(expired.effective_selection_json.contains("gpt-a"));
}

#[test]
fn guard_does_not_take_an_unrelated_card_as_the_echo_of_a_repeated_target() {
    // Any log line raises the card seq, so a newer card of A can still be from before B.
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard.begin_switch("t", "r2", A, None, Some(10), 2).unwrap();
    assert_eq!(
        action(&mut guard, A, Some(11), 3),
        ModelSwitchReconcileAction::HoldPendingStaleBaseline
    );
    let confirmed = guard.confirm_switch("t", "r2", None, 4).unwrap();
    assert_eq!(confirmed.outcome, SwitchConfirmOutcome::AwaitingHostEcho);
    assert_eq!(
        action(&mut guard, B, Some(13), 5),
        ModelSwitchReconcileAction::HoldPendingSupersededTarget
    );
    // Out of order: older than the card of B.
    assert_eq!(
        action(&mut guard, A, Some(12), 6),
        ModelSwitchReconcileAction::HoldPendingStaleSeq
    );
    assert_eq!(
        action(&mut guard, A, Some(14), 7),
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );

    // A -> B -> C -> B: the card of the first B does not end the last one.
    let mut guard = seeded(A);
    for (id, target) in [("r1", B), ("r2", C), ("r3", B)] {
        guard
            .begin_switch("t", id, target, None, Some(10), 1)
            .unwrap();
    }
    for (snapshot, seq) in [(B, 11), (C, 12)] {
        assert_eq!(
            action(&mut guard, snapshot, Some(seq), 2),
            ModelSwitchReconcileAction::HoldPendingSupersededTarget
        );
        assert!(effective_model(&guard).contains("opus-b"));
    }
    assert_eq!(
        action(&mut guard, B, Some(13), 3),
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );
}

#[test]
fn guard_accepts_the_baseline_again_once_the_replaced_switch_failed() {
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard.begin_switch("t", "r2", A, None, Some(10), 2).unwrap();
    guard.fail_switch("t", "r1", None).unwrap();
    assert_eq!(
        action(&mut guard, A, Some(10), 3),
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );
}

#[test]
fn guard_expiry_ignores_cards_from_before_the_confirm() {
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    action(&mut guard, A, Some(12), 2);
    guard.confirm_switch("t", "r1", None, 3).unwrap();
    let expired = guard.expire_switch("t", i64::MAX).unwrap().expect("ended");
    assert!(expired.effective_selection_json.contains("opus-b"));

    // The kept target is the state a later failure returns to.
    guard.begin_switch("t", "r2", C, None, None, 4).unwrap();
    let failed = guard.fail_switch("t", "r2", None).unwrap();
    assert!(
        failed
            .effective_selection_json
            .is_some_and(|selection| selection.contains("opus-b"))
    );

    // The same holds for a replaced switch that is restored after the newer one failed.
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard.begin_switch("t", "r2", C, None, Some(10), 2).unwrap();
    action(&mut guard, A, Some(12), 3);
    guard.confirm_switch("t", "r1", None, 4).unwrap();
    guard.fail_switch("t", "r2", None).unwrap();
    let expired = guard.expire_switch("t", i64::MAX).unwrap().expect("ended");
    assert!(expired.effective_selection_json.contains("opus-b"));

    // A card from after the confirm still wins.
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard.confirm_switch("t", "r1", None, 2).unwrap();
    action(&mut guard, A, Some(12), 3);
    let expired = guard.expire_switch("t", i64::MAX).unwrap().expect("ended");
    assert!(expired.effective_selection_json.contains("gpt-a"));
}

#[test]
fn guard_counts_one_card_for_one_request_of_a_repeated_target() {
    // A -> B -> A -> B: an unrelated card of A is not the second request.
    let mut guard = seeded(A);
    for (id, target) in [("r1", B), ("r2", A), ("r3", B)] {
        guard
            .begin_switch("t", id, target, None, Some(10), 1)
            .unwrap();
    }
    for (snapshot, seq) in [(A, 11), (B, 12), (B, 13), (A, 14)] {
        let held = guard
            .reconcile_snapshot("t", snapshot, Some(seq), 2)
            .unwrap();
        assert!(held.snapped_back_prevented, "seq {seq}");
        assert!(held.effective_selection_json.contains("opus-b"));
    }
    assert_eq!(
        action(&mut guard, B, Some(15), 3),
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );

    // A -> B -> C -> B -> C.
    let mut guard = seeded(A);
    for (id, target) in [("r1", B), ("r2", C), ("r3", B), ("r4", C)] {
        guard
            .begin_switch("t", id, target, None, Some(10), 1)
            .unwrap();
    }
    for (snapshot, seq) in [(B, 11), (C, 12), (B, 13)] {
        assert!(
            guard
                .reconcile_snapshot("t", snapshot, Some(seq), 2)
                .unwrap()
                .snapped_back_prevented
        );
    }
    assert_eq!(
        action(&mut guard, C, Some(14), 3),
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );
}

#[test]
fn guard_drops_a_choice_carried_over_from_a_refused_switch() {
    let mode = |guard: &ModelSwitchGuard| {
        guard
            .effective_config("t")
            .unwrap()
            .and_then(|config| config.interaction_mode)
    };
    let b_only = r#"{"instanceId":"claude","model":"opus-b"}"#;
    let mut guard = seeded(A);
    guard
        .begin_switch("t", "r1", A_PLAN, None, Some(10), 1)
        .unwrap();
    guard
        .begin_switch("t", "r2", b_only, None, Some(10), 2)
        .unwrap();
    assert_eq!(mode(&guard).as_deref(), Some("plan"));
    guard.fail_switch("t", "r1", None).unwrap();
    assert_eq!(mode(&guard).as_deref(), Some("default"));
    guard.confirm_switch("t", "r2", None, 3).unwrap();
    guard.expire_switch("t", i64::MAX).unwrap().expect("ended");
    assert_eq!(mode(&guard).as_deref(), Some("default"));
    assert!(effective_model(&guard).contains("opus-b"));

    // The same for a model carried into a switch that only chose a mode.
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard
        .begin_switch("t", "r2", r#"{"interactionMode":"plan"}"#, None, None, 2)
        .unwrap();
    assert!(effective_model(&guard).contains("opus-b"));
    guard.fail_switch("t", "r1", None).unwrap();
    assert!(effective_model(&guard).contains("gpt-a"));
    assert_eq!(
        action(&mut guard, A_PLAN, Some(11), 3),
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );
}

#[test]
fn guard_does_not_hide_or_undo_what_the_host_did_before_a_late_confirm() {
    // Another client chose C while r1 was in flight. No card of B follows.
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    action(&mut guard, C, Some(12), 2);
    guard.confirm_switch("t", "r1", None, 3).unwrap();
    assert_eq!(
        action(&mut guard, C, Some(12), 4),
        ModelSwitchReconcileAction::HoldPendingStaleBaseline,
        "the same card again proves nothing"
    );
    let mut expired = guard.clone();
    let result = expired.expire_switch("t", i64::MAX).unwrap().unwrap();
    assert!(result.effective_selection_json.contains("gemini-c"));
    assert_eq!(
        action(&mut guard, C, Some(13), 5),
        ModelSwitchReconcileAction::SupersededByExternalSnapshot
    );

    // The host published B and went back to A before r1 was answered: r1 is over.
    let mut guard = seeded(A);
    guard.begin_switch("t", "r1", B, None, Some(10), 1).unwrap();
    guard.begin_switch("t", "r2", C, None, Some(10), 2).unwrap();
    action(&mut guard, B, Some(11), 3);
    action(&mut guard, A, Some(12), 4);
    guard.confirm_switch("t", "r1", None, 5).unwrap();
    let failed = guard.fail_switch("t", "r2", None).unwrap();
    assert!(failed.pending.is_none());
    assert!(effective_model(&guard).contains("gpt-a"));
}
