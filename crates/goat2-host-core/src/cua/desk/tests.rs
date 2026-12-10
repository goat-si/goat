use goat2_contracts::{Actor, CreationSource, InputSource, ThreadCard, ThreadKind};

use super::*;
use crate::cua::desk_log::is_attempt_of;

fn person_input(id: &str) -> LogEvent {
    LogEvent::InputAccepted(
        serde_json::from_value(serde_json::json!({
            "inputId": id, "from": InputSource::User, "mode": "followup", "text": "x", "clientRequestId": id,
        }))
        .unwrap(),
    )
}

fn run_started(run: &str, input: &str) -> LogEvent {
    LogEvent::RunStarted(goat2_contracts::RunStarted {
        run_id: RunId::new(run),
        input_ids: vec![goat2_contracts::InputId::new(input)],
        generation: 1,
        engine_ref: None,
    })
}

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

/// One finished person run that asked for `app` and got `outcome`.
fn app_run(t: &ThreadId, n: usize, app: &str, outcome: RequestOutcome) -> Vec<LogEvent> {
    let (run, input) = (format!("run_{n}"), format!("in_{n}"));
    let ask = request_id(t, &RunId::new(run.as_str()), app);
    vec![
        person_input(&input),
        run_started(&run, &input),
        opened_app(ask.clone(), Some(run.as_str()), RequestOrigin::Engine, app),
        resolved(ask, outcome),
        run_finished(&run),
    ]
}

const APPS: [&str; 4] = [
    "com.apple.Keynote",
    "com.apple.Pages",
    "com.apple.Numbers",
    "com.apple.Notes",
];

include!("view_tests.rs");
include!("audit_tests.rs");
include!("revoke_e2e_tests.rs");
include!("request_log_tests.rs");
include!("full_access_tests.rs");
include!("person_run_tests.rs");
include!("mention_tests.rs");
include!("dispatched_full_access_tests.rs");
include!("wake_lifecycle_tests.rs");
