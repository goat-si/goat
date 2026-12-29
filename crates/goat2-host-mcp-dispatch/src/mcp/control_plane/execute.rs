//! Sends the steps of a plan and keeps its receipt.

use futures_util::future::join_all;
use goat2_contracts::{
    ActionStep, BotId, ClientFrame, ControlAction, ControlFrame, ControlRiskClass, HostSettings,
    MachineRef, ProviderAccountEdit, ProviderConfigPatch, ProviderInstanceId, SettingUpdate,
    ThreadId,
};
use serde_json::{Map, Value, json};

use super::approval::{Approvals, Kept};
use super::receipts::{self, Receipt, ReceiptStep, StepState};
use super::resolve::Resolved;
use super::review::{private_value, settings_of, shown_value};
use super::{Refused, receipts_unavailable};
use crate::api::{ErrorCode, SurfaceError, SurfaceResult, WsHost};
use crate::control::settings as rules;
use crate::control::{accounts, machine as machines, remote_settings};
use crate::core::Host;
use crate::providers::account_moves::default_account;

pub(super) fn new_receipt(resolved: &Resolved, run_id: String, thread_id: String) -> Receipt {
    let steps = resolved.plan.steps().iter().zip(&resolved.risks);
    Receipt {
        run_id,
        thread_id,
        plan_hash: resolved.plan.plan_hash_hex(),
        started_at: crate::util::now_rfc3339(),
        steps: steps
            .map(|(step, class)| ReceiptStep {
                id: step.id.clone(),
                control: class.control.id.to_owned(),
                machine: resolved.machine(step).cloned(),
                state: StepState::NotRun,
                after: step.action.after(),
                before: None,
                result: None,
                reason: None,
            })
            .collect(),
        approval_id: None,
        asked_hash: None,
        lease_id: None,
        undo_of: None,
    }
}

pub(super) struct Finished {
    pub receipt: Receipt,
    pub error: Option<SurfaceError>,
    /// The receipt on disk says the same.
    pub saved: bool,
}

/// Sends the steps batch by batch and stops at the first one that fails. The caller holds no lock of the thread: a step
/// takes the command lock, and Stop takes the two the other way round. stop is asked before each batch.
pub(super) async fn run_steps(
    host: &Host,
    approvals: &Approvals,
    resolved: &Resolved,
    order: &[Vec<usize>],
    mut receipt: Receipt,
    stop: impl Fn() -> Option<SurfaceError>,
) -> Finished {
    let store = receipts::store(host);
    let _running = approvals.mark_running(&receipt.run_id);
    // Every attempt is its own set of commands, so the host never answers one with the failure of another.
    let attempt = receipt.approval_id.clone().unwrap_or_default();
    let mut error: Option<SurfaceError> = None;
    let mut saved = true;
    for batch in order {
        if let Some(stopped) = stop() {
            error = Some(stopped);
            break;
        }
        // Should GOAT stop now, the receipt must not say these steps did not run.
        for index in batch {
            receipt.steps[*index].state = StepState::Unknown;
        }
        if store.save(&receipt).await.is_err() {
            for index in batch {
                receipt.steps[*index].state = StepState::NotRun;
            }
            error = Some(receipts_unavailable());
            break;
        }
        let sent = batch.iter().map(|index| {
            let step = &resolved.plan.steps()[*index];
            let key = crate::util::stable_id(&[&receipt.run_id, &attempt, &step.id]);
            let routine = resolved.risks[*index].risk == ControlRiskClass::R0Routine;
            apply(
                host,
                resolved.machine(step),
                step,
                routine,
                format!("mcp_{key}"),
            )
        });
        for (index, outcome) in batch.iter().zip(join_all(sent).await) {
            let step = &mut receipt.steps[*index];
            step.state = outcome.state;
            step.before = outcome.before;
            step.result = outcome.result;
            step.reason = outcome.error.as_ref().map(|error| error.reason.clone());
            if let Some(kept) = outcome.kept {
                approvals.keep(&receipt.run_id, &step.id, kept);
            }
            if let Some(failed) = outcome.error {
                error.get_or_insert(failed);
            }
        }
        saved = store.save(&receipt).await.is_ok();
        if error.is_some() {
            break;
        }
    }
    Finished {
        receipt,
        error,
        saved,
    }
}

struct Outcome {
    state: StepState,
    before: Option<Value>,
    result: Option<Value>,
    /// What only the person may see. It stays in memory, for the person's own Undo.
    kept: Option<Kept>,
    error: Option<SurfaceError>,
}

impl Outcome {
    fn new(state: StepState) -> Self {
        Self {
            state,
            before: None,
            result: None,
            kept: None,
            error: None,
        }
    }

    fn failed(before: Option<Value>, refused: SurfaceResult) -> Self {
        let error = match refused {
            SurfaceResult::Error { error } => error,
            _ => receipts_unavailable(),
        };
        let unknown = matches!(error.code, ErrorCode::UnknownOutcome | ErrorCode::Timeout)
            || error.reason == "unknown_outcome";
        Self {
            before,
            error: Some(error),
            ..Self::new(if unknown {
                StepState::Unknown
            } else {
                StepState::Failed
            })
        }
    }

    fn of(sent: Result<(), SurfaceResult>) -> Self {
        match sent {
            Ok(()) => Self::new(StepState::Applied),
            Err(refused) => Self::failed(None, refused),
        }
    }
}

async fn send(
    host: &Host,
    machine: Option<&MachineRef>,
    frame: ClientFrame,
) -> Result<(), SurfaceResult> {
    match machine {
        Some(machine) => Box::pin(remote_settings::call_remote(host, machine, frame))
            .await
            .map(drop),
        None => WsHost::command(host, frame)
            .await
            .map(drop)
            .map_err(|error| crate::control::command_error_to_surface(host, error)),
    }
}

async fn apply(
    host: &Host,
    machine: Option<&MachineRef>,
    step: &ActionStep,
    routine: bool,
    key: String,
) -> Outcome {
    let req_id = "mcp".to_owned();
    let client_request_id = key;
    match &step.action {
        ControlAction::UpdateSetting(update) => {
            set(host, machine, update, routine, client_request_id).await
        }
        ControlAction::SetDefaultAccount {
            driver,
            instance_id,
            expected,
        } => {
            let Some(instance_id) = instance_id else {
                return Outcome::failed(None, *super::invalid("the step names no account"));
            };
            let edit = ProviderAccountEdit::SetDefault {
                instance_id: ProviderInstanceId::new(instance_id.as_str()),
                expected: expected.clone(),
            };
            let default = |settings: &HostSettings| json!(default_account(settings, driver));
            let before = match settings_of(host, machine).await {
                Ok(settings) => default(&settings),
                Err(refused) => return Outcome::failed(None, refused),
            };
            let applied = accounts::apply(host, machine, client_request_id, driver, edit).await;
            let mut outcome = Outcome::of(applied.map(drop));
            if outcome.state == StepState::Applied {
                outcome.kept = Some(Kept {
                    before,
                    left: json!(instance_id),
                });
            }
            outcome
        }
        ControlAction::EnsureProviderAccount {
            driver,
            instance_id,
        } => {
            match driver_of(host, machine, instance_id).await {
                Ok(Some(found)) if found == *driver => return Outcome::new(StepState::Unchanged),
                Ok(_) => {}
                Err(refused) => return Outcome::failed(None, refused),
            }
            let frame = ClientFrame::SetProviderInstance {
                req_id,
                client_request_id,
                instance_id: ProviderInstanceId::new(instance_id.as_str()),
                driver: driver.clone(),
                acp_agent_id: None,
                enabled: true,
                display_name: None,
                config: ProviderConfigPatch::default(),
                environment: Vec::new(),
                create_only: true,
                machine: None,
            };
            Outcome::of(send(host, machine, frame).await)
        }
        ControlAction::InvokeControlFrame { frame } => {
            let frame = match frame {
                ControlFrame::SetMachineEnabled { node_id, enabled } => {
                    ClientFrame::SetMachineEnabled {
                        req_id,
                        client_request_id,
                        machine: MachineRef {
                            node_id: node_id.clone(),
                            name: node_id.clone(),
                        },
                        enabled: *enabled,
                    }
                }
                ControlFrame::ForgetMachine { node_id } => {
                    let answer =
                        machines::forget_authorized(host, node_id, client_request_id).await;
                    return Outcome::of(if answer.is_error() {
                        Err(answer)
                    } else {
                        Ok(())
                    });
                }
                ControlFrame::RemoveMcpServer { name } => ClientFrame::RemoveMcpServer {
                    req_id,
                    client_request_id,
                    name: name.clone(),
                    machine: None,
                },
                ControlFrame::DeleteProviderInstance { instance_id } => {
                    ClientFrame::DeleteProviderInstance {
                        req_id,
                        client_request_id,
                        instance_id: ProviderInstanceId::new(instance_id.as_str()),
                        machine: None,
                    }
                }
                ControlFrame::DeleteBot { bot_id } => ClientFrame::DeleteBot {
                    req_id,
                    client_request_id,
                    bot_id: BotId::new(bot_id.as_str()),
                    machine: None,
                },
                ControlFrame::DeleteThread { thread_id } => ClientFrame::DeleteThread {
                    req_id,
                    client_request_id,
                    thread_id: ThreadId::new(thread_id.as_str()),
                    machine: None,
                },
            };
            Outcome::of(send(host, machine, frame).await)
        }
    }
}

async fn driver_of(
    host: &Host,
    machine: Option<&MachineRef>,
    instance_id: &str,
) -> Result<Option<String>, SurfaceResult> {
    Ok(match machine {
        None => (host.providers_service().instance(instance_id)).map(|entry| entry.driver),
        Some(machine) => {
            let (entries, _) = remote_settings::fetch_remote_providers(host, machine).await?;
            let mut entries = entries.into_iter();
            entries
                .find(|entry| entry.instance_id.as_str() == instance_id)
                .map(|entry| entry.driver)
        }
    })
}

/// Changes one setting. The value before and the value read back go to the receipt only for settings agents may read.
async fn set(
    host: &Host,
    machine: Option<&MachineRef>,
    update: &SettingUpdate,
    routine: bool,
    key: String,
) -> Outcome {
    let (name, value) = (update.key(), update.value());
    let settings = match settings_of(host, machine).await {
        Ok(settings) => settings,
        Err(refused) => return Outcome::failed(None, refused),
    };
    let before = shown_value(&settings, name, Some(value));
    if before.as_ref() == Some(value) {
        return Outcome {
            result: before.clone(),
            before,
            ..Outcome::new(StepState::Unchanged)
        };
    }
    let frame = match frame_for(update, routine, key) {
        Ok(frame) => frame,
        Err(refused) => return Outcome::failed(before, *refused),
    };
    if let Err(refused) = send(host, machine, frame).await {
        return Outcome::failed(before, refused);
    }
    let now = settings_of(host, machine).await.ok();
    let kept = || {
        Some(Kept {
            before: private_value(&settings, name)?,
            left: private_value(now.as_ref()?, name)?,
        })
    };
    Outcome {
        result: (now.as_ref()).and_then(|now| shown_value(now, name, Some(value))),
        kept: if before.is_none() { kept() } else { None },
        before,
        ..Outcome::new(StepState::Applied)
    }
}

fn frame_for(update: &SettingUpdate, routine: bool, key: String) -> Result<ClientFrame, Refused> {
    let patch = Map::from_iter([(update.key().to_owned(), update.value().clone())]);
    let frame = if routine && rules::is_agent_writable(update.key()) {
        rules::build_update_frame("mcp".to_owned(), key, &patch)
    } else {
        // A person approved it, or its safe direction is routine, such as finalConfirm on.
        rules::build_human_update_frame("mcp".to_owned(), key, &patch)
    };
    frame.map_err(|error| Box::new((*error).into()))
}
