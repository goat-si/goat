use goat2_contracts::{Actor, CreationSource, InputSource, ThreadKind};

use super::*;
use crate::HostMcp as _;
use crate::core::Host;
use crate::cua::engine::ApprovalDesk;
use goat2_contracts::LogEvent;
use goat2_contracts::RequestId;
use goat2_contracts::RequestOutcome;
use goat2_contracts::RunId;
use goat2_contracts::ThreadId;

fn run_finished(run: &str) -> LogEvent {
    LogEvent::RunFinished(goat2_contracts::RunFinished {
        run_id: RunId::new(run),
        outcome: goat2_contracts::RunOutcome::Completed,
        stopped_by: None,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    })
}

async fn until(host: &Host, what: &str, mut ok: impl FnMut(&Host) -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if ok(host) {
                return;
            }
            // discipline-allow: test-fixed-sleep polling host state in test
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

async fn wait_for_steer(host: &Host, thread: &ThreadId, run: &RunId, key: &str) {
    until(host, "steer accepted", |host| {
        let lines = host.store().read_after(thread, 0).unwrap();
        let Some(id) = lines.iter().find_map(|l| match &l.event {
            LogEvent::InputAccepted(i) if i.client_request_id == key => Some(i.input_id.clone()),
            _ => None,
        }) else {
            return false;
        };
        lines.iter().any(|l| {
            matches!(&l.event, LogEvent::InputDelivered(d)
                if d.input_id == id
                    && &d.run_id == run
                    && d.outcome == goat2_contracts::DeliveryOutcome::Accepted)
        })
    })
    .await;
}

include!("dispatched_full_access_tests.rs");
include!("wake_lifecycle_tests.rs");
include!("midrun_steer_provenance_tests.rs");
include!("remote_launch_person_turn_tests.rs");
