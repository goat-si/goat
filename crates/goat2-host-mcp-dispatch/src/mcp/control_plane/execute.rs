//! Sends the steps of a plan and keeps its receipt.

use futures_util::future::join_all;
use goat2_contracts::{
    ActionStep, BotId, ClientFrame, ControlAction, ControlFrame, HostSettings, ListedFrame,
    MachineRef, ManagedSecretEntry, ProviderAccountEdit, ProviderConfigPatch, ProviderInstanceId,
    SettingUpdate, SshConnectOutcome, SshConnectResult, ThreadId, VaultAgentAccessPolicy,
    VaultItemKind,
};
use serde_json::{Map, Value, json};

use super::Refused;
use super::approval::{Kept, Running};
use super::receipts::{self, Receipt, ReceiptStep, StepState};
use super::receipts_unavailable;
use super::resolve::Resolved;
use super::review::shown_value;
use crate::api::{ErrorCode, SurfaceError, SurfaceResult};
use crate::control::settings::{self as rules, settings_of};
use crate::control::{accounts, machine as machines, remote_settings};
use crate::core::Host;
use crate::mcp::refusal;
use crate::providers::account_moves::default_account;

pub(super) fn new_receipt(
    host: &Host,
    resolved: &Resolved,
    run_id: String,
    thread_id: String,
) -> Receipt {
    let after = |step: &ActionStep| {
        let mut after = step.action.after();
        crate::control::redact_host_value(host, &mut after);
        after
    };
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
                after: after(step),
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
pub(super) async fn run_steps<F, Fut>(
    host: &Host,
    running: &Running,
    resolved: &Resolved,
    order: &[Vec<usize>],
    mut receipt: Receipt,
    mut stop: F,
) -> Finished
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<SurfaceError>>,
{
    let store = receipts::store(host);
    let approvals = &running.approvals;
    // Every attempt is its own set of commands, so the host never answers one with the failure of another.
    let attempt = receipt.approval_id.clone().unwrap_or_default();
    let mut error: Option<SurfaceError> = None;
    let mut saved = true;
    for batch in order {
        if let Some(stopped) = stop().await {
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
            apply(host, resolved.machine(step), step, format!("mcp_{key}"))
        });
        for (index, outcome) in batch.iter().zip(join_all(sent).await) {
            let step = &mut receipt.steps[*index];
            step.state = outcome.state;
            let shown = |value: &Option<Value>| {
                let value = value.clone();
                value.map(|value| rules::shown_setting(host, &step.control, value))
            };
            let (before, result) = (shown(&outcome.before), shown(&outcome.result));
            let is_hidden = before != outcome.before || result != outcome.result;
            let raw = (outcome.before.zip(outcome.result)).filter(|_| is_hidden);
            let raw = raw.map(|(before, left)| Kept { before, left });
            (step.before, step.result) = (before, result);
            step.reason = outcome.error.as_ref().map(|error| error.reason.clone());
            if let Some(kept) = outcome.kept.or(raw) {
                approvals.keep(&receipt.run_id, &step.id, kept);
            }
            if let Some(answer) = outcome.answer {
                approvals.hold_answer(&receipt.run_id, &step.id, answer);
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
    /// What an action answered. The calling run sees it once.
    answer: Option<Value>,
    error: Option<SurfaceError>,
}

impl Outcome {
    fn new(state: StepState) -> Self {
        Self {
            state,
            before: None,
            result: None,
            kept: None,
            answer: None,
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

async fn apply(
    host: &Host,
    machine: Option<&MachineRef>,
    step: &ActionStep,
    key: String,
) -> Outcome {
    let req_id = "mcp".to_owned();
    let client_request_id = key;
    match &step.action {
        ControlAction::UpdateSetting(update) => set(host, machine, update, client_request_id).await,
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
            Outcome::of(rules::send(host, machine, frame).await.map(drop))
        }
        ControlAction::InvokeControlFrame {
            frame: ControlFrame::Listed(listed),
        } => match invoke(host, machine, listed, &client_request_id).await {
            Ok(answer) => Outcome {
                answer: Some(shown_answer(host, answer)),
                ..Outcome::new(StepState::Applied)
            },
            Err(refused) => Outcome::failed(None, refused),
        },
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
                ControlFrame::Listed(_) => unreachable!("sent above"),
            };
            Outcome::of(rules::send(host, machine, frame).await.map(drop))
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

async fn invoke(
    host: &Host,
    machine: Option<&MachineRef>,
    listed: &ListedFrame,
    key: &str,
) -> Result<Value, SurfaceResult> {
    let frame =
        |key: &str| (listed.to_frame(key)).map_err(|error| super::invalid(error.to_string()));
    let first = frame(key).map_err(|refused| *refused)?;
    if let ClientFrame::RotateSecret { id, .. } | ClientFrame::RevokeSecret { id, .. } = &first {
        check_secret(host, id, format!("{key}_kind")).await?;
    }
    let answer = rules::send(host, machine, first).await?;
    if listed.id() != "ssh_connect" {
        return Ok(answer);
    }
    let mut result = ssh_result(answer).map_err(|refused| *refused)?;
    // Only a host nobody connected to before asks this. A key that changed is a failure.
    if result.outcome == SshConnectOutcome::NeedsTrust {
        let mut again = frame(&format!("{key}_trust")).map_err(|refused| *refused)?;
        let first_review = result.trust_token.take();
        if let ClientFrame::SshConnect { trust_token, .. } = &mut again {
            trust_token.clone_from(&first_review);
        }
        let answer = rules::send(host, None, again).await;
        let withdraw = |token: &String| host.ssh_connector().withdraw_review(token);
        first_review.iter().for_each(withdraw);
        result = ssh_result(answer?).map_err(|refused| *refused)?;
        result.trust_token.iter().for_each(withdraw);
    }
    let is_linked = result.outcome == SshConnectOutcome::Connected;
    let view = crate::mcp::ssh_connect::agent_view(result);
    if is_linked {
        return Ok(json!({ "sshConnect": view }));
    }
    Err(SurfaceResult::err(
        ErrorCode::FailedPrecondition,
        "ssh_connect_failed",
        format!("The machine was not linked: {view}"),
        false,
    ))
}

fn ssh_result(answer: Value) -> Result<SshConnectResult, Refused> {
    serde_json::from_value(answer["sshConnect"].clone()).map_err(|_| {
        Box::new(SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "Linking the machine gave no result. Look at machine.list before trying again.",
            false,
        ))
    })
}

/// An agent changes only plain values: never a login, a card or a code generator, and never what its owner shares with
/// no agent.
async fn check_secret(host: &Host, id: &str, key: String) -> Result<(), SurfaceResult> {
    let list = ClientFrame::ListSecrets {
        req_id: "mcp".to_owned(),
        client_request_id: key,
        machine: None,
    };
    let listed = rules::send(host, None, list).await?;
    let entries: Vec<ManagedSecretEntry> =
        serde_json::from_value(listed["secrets"].clone()).unwrap_or_default();
    let Some(entry) = entries.into_iter().find(|entry| entry.id == id) else {
        return Err(refusal::not_found(
            "secret_not_found",
            "There is no such saved secret.",
        ));
    };
    let item = entry.vault.unwrap_or_default();
    if item.agent_access == Some(VaultAgentAccessPolicy::NeverShare) {
        return Err(refusal::denied(
            "secret_never_shared",
            "The owner shares this Vault item with no agent. Nothing changed.",
        ));
    }
    match item.item_kind {
        None | Some(VaultItemKind::Secret | VaultItemKind::ApiKey) => Ok(()),
        Some(_) => Err(refusal::denied(
            "not_allowed",
            "Only a person changes a login, a card or a code generator. Nothing changed.",
        )),
    }
}

/// The answer without saved secrets. An invite or a new client token stays, because it exists only here.
fn shown_answer(host: &Host, mut answer: Value) -> Value {
    let once = ["/phoneInvite", "/machineInvite", "/fleetRouting/token"];
    let once = once.map(|path| (path, answer.pointer_mut(path).map(Value::take)));
    if let Some(server) = answer.get_mut("mcpServer") {
        *server = goat2_contracts::mask_mcp_server(server.take());
    }
    crate::control::redact_host_value(host, &mut answer);
    for (path, value) in once {
        if let (Some(value), Some(slot)) = (value, answer.pointer_mut(path)) {
            *slot = value;
        }
    }
    answer
}

async fn set(
    host: &Host,
    machine: Option<&MachineRef>,
    update: &SettingUpdate,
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
    let patch = Map::from_iter([(name.to_owned(), value.clone())]);
    if let Err(refused) = rules::apply(host, machine, &key, &patch).await {
        return Outcome::failed(before, refused);
    }
    let now = settings_of(host, machine).await.ok();
    Outcome {
        result: now.and_then(|now| shown_value(&now, name, Some(value))),
        before,
        ..Outcome::new(StepState::Applied)
    }
}
