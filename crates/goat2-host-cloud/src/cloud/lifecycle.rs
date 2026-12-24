//! Where a cloud session is, and what a thread that shows it says.

use goat2_contracts::{CloudAgentLifecycle, CloudAgentSessionState, RunId, ThreadStatus};

/// The thread status of a session. A state of a newer provider or GOAT counts as idle.
pub fn thread_status(lifecycle: &CloudAgentLifecycle) -> ThreadStatus {
    match lifecycle {
        CloudAgentLifecycle::Submitting => ThreadStatus::Queued,
        CloudAgentLifecycle::Booting | CloudAgentLifecycle::Running => ThreadStatus::Running,
        CloudAgentLifecycle::WaitingInput
        | CloudAgentLifecycle::BudgetPaused
        | CloudAgentLifecycle::Unconfirmed => ThreadStatus::NeedsYou,
        CloudAgentLifecycle::PrReady
        | CloudAgentLifecycle::Sleeping
        | CloudAgentLifecycle::Expired
        | CloudAgentLifecycle::Unknown(_) => ThreadStatus::Idle,
        CloudAgentLifecycle::Failed => ThreadStatus::Failed,
    }
}

/// Only a session that works now has an active run. Clients follow a session with an active run live, so a run on a
/// sleeping one would wake its machine.
pub fn settle_run(state: &mut CloudAgentSessionState) {
    state.active_run_id = state
        .lifecycle
        .is_active()
        .then(|| RunId::new(format!("cloud:{}", state.id)));
}

/// Whether a session still needs its row: it runs, waits for a person, or may be running unseen.
pub fn is_open(lifecycle: &CloudAgentLifecycle) -> bool {
    !matches!(
        lifecycle,
        CloudAgentLifecycle::PrReady
            | CloudAgentLifecycle::Sleeping
            | CloudAgentLifecycle::Expired
            | CloudAgentLifecycle::Failed
            | CloudAgentLifecycle::Unknown(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_working_session_has_a_run() {
        use CloudAgentLifecycle as L;
        let cases = [
            (L::Submitting, ThreadStatus::Queued, false),
            (L::Booting, ThreadStatus::Running, true),
            (L::Running, ThreadStatus::Running, true),
            (L::WaitingInput, ThreadStatus::NeedsYou, false),
            (L::BudgetPaused, ThreadStatus::NeedsYou, false),
            (L::PrReady, ThreadStatus::Idle, false),
            (L::Sleeping, ThreadStatus::Idle, false),
            (L::Expired, ThreadStatus::Idle, false),
            (L::Failed, ThreadStatus::Failed, false),
            (L::Unconfirmed, ThreadStatus::NeedsYou, false),
            (L::Unknown("new".into()), ThreadStatus::Idle, false),
        ];
        for (lifecycle, status, runs) in cases {
            assert_eq!(thread_status(&lifecycle), status, "{lifecycle:?}");
            let mut state: CloudAgentSessionState = serde_json::from_value(serde_json::json!({
                "id": "s", "providerId": "devinCloud", "providerInstanceId": "i",
                "lifecycle": lifecycle, "activeRunId": "stale",
                "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-24T00:00:00Z",
            }))
            .unwrap();
            settle_run(&mut state);
            assert_eq!(state.active_run_id.is_some(), runs, "{lifecycle:?}");
        }
    }
}
