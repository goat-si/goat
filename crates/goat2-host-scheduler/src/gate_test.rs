//! Trying a routine's gate script without running the routine (`test_gate_script`): nothing is recorded, no thread starts
//! and no model is asked. The script itself runs for real.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use goat2_contracts::{GateScriptOutcome, GateScriptTest};
use goat2_host_core::core::Host;
use goat2_host_ports::api::{Command, CommandError, CommandValue, Reason, command_error};
use goat2_host_ports::scheduled_tasks::edit::{
    normalize_gate_script, normalize_gate_timeout_ms, schedule_command_error, validate_ws_task_id,
};
use goat2_host_ports::scheduled_tasks::{ScheduleError, ScheduledTaskService};

use crate::gate_script::{GateDecision, GateExecutionRequest, run_gate_script};

/// Routines whose script is being tried: (data folder, id).
static TESTING: Mutex<Option<HashSet<Key>>> = Mutex::new(None);
type Key = (std::path::PathBuf, String);

/// Takes the one test a routine may have at a time.
struct Testing(Key);

impl Testing {
    fn begin(key: Key) -> Result<Self, ScheduleError> {
        let mut testing = TESTING.lock().unwrap_or_else(PoisonError::into_inner);
        if !testing.get_or_insert_default().insert(key.clone()) {
            return Err(ScheduleError::Conflict(
                "a test of this gate script is still running".to_owned(),
            ));
        }
        Ok(Self(key))
    }
}

impl Drop for Testing {
    fn drop(&mut self) {
        let mut testing = TESTING.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(testing) = testing.as_mut() {
            testing.remove(&self.0);
        }
    }
}

/// Answers a `test_gate_script` command.
pub(crate) async fn answer(
    service: &Arc<ScheduledTaskService>,
    host: &Host,
    frame: Command,
) -> Result<CommandValue, CommandError> {
    let Command::TestGateScript {
        scheduled_task_id: id,
        gate_script,
        gate_timeout_ms,
        ..
    } = frame
    else {
        return Err(command_error(Reason::Internal, "not a gate script test"));
    };
    validate_ws_task_id(&id)?;
    let timeout_ms = gate_timeout_ms.map(u64::from);
    let tested = test_gate(service, host, &id, gate_script, timeout_ms)
        .await
        .map_err(schedule_command_error)?;
    Ok(CommandValue {
        gate_script_test: Some(Box::new(tested)),
        ..CommandValue::default()
    })
}

/// Runs the stored script, or `script` in its place, where and how a real run of the routine would.
async fn test_gate(
    service: &Arc<ScheduledTaskService>,
    host: &Host,
    task_id: &str,
    script: Option<String>,
    timeout_ms: Option<u64>,
) -> Result<GateScriptTest, ScheduleError> {
    let task = service
        .get_task(task_id)?
        .ok_or_else(|| ScheduleError::NotFound(format!("scheduled task '{task_id}' not found")))?;
    let script = normalize_gate_script(script)?
        .or_else(|| task.gate_script.clone())
        .ok_or_else(|| {
            ScheduleError::InvalidRequest("this routine has no gateScript to test".to_owned())
        })?;
    let timeout_ms = normalize_gate_timeout_ms(timeout_ms)?.or(task.gate_timeout_ms);
    let (cwd, mode) = crate::runner::resolve_gate_context(host, &task)?;
    let _testing = Testing::begin((host.options().data_dir.clone(), task.id.clone()))?;
    let started = Instant::now();
    let decision = run_gate_script(GateExecutionRequest {
        task_id: &task.id,
        firing_id: "test",
        script: &script,
        cwd: Path::new(&cwd),
        timeout_ms,
        effective_runtime_mode: &mode,
    })
    .await;
    let duration_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
    let (outcome, output, reason) = match decision {
        GateDecision::Proceed { output } => (GateScriptOutcome::Proceed, output, None),
        GateDecision::SkipNoop { reason } => (GateScriptOutcome::Skip, None, Some(reason)),
        GateDecision::Failed { error } => (GateScriptOutcome::Failed, None, Some(error)),
    };
    Ok(GateScriptTest {
        outcome,
        output,
        reason,
        duration_ms,
    })
}
