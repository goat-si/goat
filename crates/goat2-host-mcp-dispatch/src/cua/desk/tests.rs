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

include!("dispatched_full_access_tests.rs");
include!("wake_lifecycle_tests.rs");
include!("midrun_steer_provenance_tests.rs");
include!("remote_launch_person_turn_tests.rs");
