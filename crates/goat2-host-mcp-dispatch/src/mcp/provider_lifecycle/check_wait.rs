//! After a provider accepted a sign-in, the machine that owns the entry checks which account it is. The commands
//! answer verifying at once. These waits give the check a bounded time to end, without the run's lock.

use std::time::Duration;

use goat2_contracts::{
    MachineRef, ProviderAuthFailure, ProviderAuthFailureReason, ProviderAuthPhase,
    ProviderAuthState, ServerProviderEntry,
};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::api::{ErrorCode, SurfaceResult, WsHost};
use crate::core::Host;
use crate::providers::mcp_list::{mask_emails, mask_emails_in};

/// How long a call waits for the end of a check. provider.login with action status reads it later.
const CHECK_WAIT: Duration = Duration::from_secs(25);
/// How often another machine is asked.
const ASK_EVERY: Duration = Duration::from_secs(1);

fn ended(state: &ProviderAuthState) -> bool {
    matches!(
        state.phase,
        ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled
    )
}

/// The state of the same flow in a list of providers.
fn same_flow(
    entries: &[ServerProviderEntry],
    state: &ProviderAuthState,
) -> Option<ProviderAuthState> {
    entries
        .iter()
        .find(|entry| entry.instance_id == state.instance_id)?
        .auth_flow
        .clone()
        .filter(|flow| flow.flow_id == state.flow_id)
}

/// The end of a flow that is being verified on this machine, or its newest state when the time is over.
pub(super) async fn on_this_machine(host: &Host, state: ProviderAuthState) -> ProviderAuthState {
    follow(WsHost::watch_providers(host), state).await
}

async fn follow(
    mut list: tokio::sync::watch::Receiver<crate::providers::ProviderList>,
    mut state: ProviderAuthState,
) -> ProviderAuthState {
    if state.phase != ProviderAuthPhase::Verifying {
        return state;
    }
    let until = Instant::now() + CHECK_WAIT;
    loop {
        let now = list
            .borrow_and_update()
            .as_deref()
            .and_then(|entries| same_flow(entries, &state));
        if let Some(now) = now {
            state = now;
        }
        if ended(&state) {
            return state;
        }
        match tokio::time::timeout_at(until, list.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) | Err(_) => return state,
        }
    }
}

/// [on_this_machine] for a flow on another machine, which is asked for its list.
pub(super) async fn on_machine(
    host: &Host,
    machine: &MachineRef,
    mut state: ProviderAuthState,
) -> ProviderAuthState {
    if state.phase != ProviderAuthPhase::Verifying {
        return state;
    }
    let until = Instant::now() + CHECK_WAIT;
    while !ended(&state) && Instant::now() + ASK_EVERY < until {
        tokio::time::sleep(ASK_EVERY).await;
        let list = crate::control::remote_settings::fetch_remote_providers(host, machine);
        match tokio::time::timeout_at(until, Box::pin(list)).await {
            Ok(Ok((entries, _))) => {
                if let Some(now) = same_flow(&entries, &state) {
                    state = now;
                }
            }
            // A failed read says nothing about the check: ask again.
            Ok(Err(_)) => {}
            Err(_) => break,
        }
    }
    state
}

/// The entry that already uses the account, when that is why the sign-in was refused.
fn duplicate(state: &ProviderAuthState) -> Option<&ProviderAuthFailure> {
    state
        .failure
        .as_ref()
        .filter(|failure| failure.reason == ProviderAuthFailureReason::DuplicateAccount)
}

/// The failure of a flow as a tool answer shows it.
pub(super) fn failure_value(state: &ProviderAuthState) -> Option<Value> {
    state.failure.as_ref().map(|failure| {
        json!({
            "reason": failure.reason,
            "instanceId": failure.instance_id,
            "alias": failure.alias.as_deref().map(mask_emails),
        })
    })
}

/// The error of a sign-in that ended on an account another entry uses.
pub(super) fn duplicate_account(
    host: &Host,
    state: &ProviderAuthState,
    machine: Option<&MachineRef>,
) -> Option<SurfaceResult> {
    let failure = duplicate(state)?;
    let name = failure
        .alias
        .as_deref()
        .unwrap_or(failure.instance_id.as_str());
    // The host's own sentence also says whether this entry was signed out again.
    let message = match state.message.as_deref() {
        Some(message) => message.to_owned(),
        None => format!("This account is already signed in as {name}."),
    };
    let message = mask_emails(&crate::control::redact_host_text(host, &message));
    let mut details = json!({
        "instanceId": failure.instance_id,
        "alias": failure.alias,
        "flowId": state.flow_id,
    });
    if let Some(machine) = machine {
        details["machine"] = json!(machine);
    }
    crate::control::redact_host_value(host, &mut details);
    mask_emails_in(&mut details);
    let mut answer = SurfaceResult::err(ErrorCode::Conflict, "duplicate_account", message, false);
    if let SurfaceResult::Error { error } = &mut answer {
        error.details = Some(details);
    }
    Some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(phase: &str, flow: &str) -> ProviderAuthState {
        serde_json::from_value(json!({
            "instanceId": "codex_new", "phase": phase, "flowId": flow, "authorizationUrl": null,
            "expiresAt": null, "message": null,
        }))
        .unwrap()
    }

    fn list(flow: ProviderAuthState) -> crate::providers::ProviderList {
        let mut entry: ServerProviderEntry = serde_json::from_str(include_str!(
            "../../../../goat2-contracts/tests/fixtures/server_provider_entry/codex.json"
        ))
        .unwrap();
        entry.instance_id = "codex_new".into();
        entry.auth_flow = Some(flow);
        Some(vec![entry])
    }

    #[tokio::test(start_paused = true)]
    async fn a_check_that_does_not_end_answers_verifying_after_25_seconds() {
        let (_keep, watch) = tokio::sync::watch::channel(list(state("verifying", "f")));
        let began = Instant::now();
        let shown = follow(watch, state("verifying", "f")).await;
        assert_eq!(shown.phase, ProviderAuthPhase::Verifying);
        assert_eq!(began.elapsed(), Duration::from_secs(25));
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_end_of_the_same_flow_ends_the_wait() {
        let (lists, watch) = tokio::sync::watch::channel(list(state("succeeded", "older")));
        let began = Instant::now();
        let waiting = tokio::spawn(follow(watch, state("verifying", "f")));
        for (flow, phase) in [("newer", "failed"), ("f", "verifying"), ("f", "failed")] {
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert!(!waiting.is_finished());
            lists.send_replace(list(state(phase, flow)));
        }
        let shown = waiting.await.unwrap();
        assert_eq!(
            (shown.phase, began.elapsed()),
            (ProviderAuthPhase::Failed, Duration::from_secs(6))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_flow_that_waits_for_a_person_is_answered_at_once() {
        let (_keep, watch) = tokio::sync::watch::channel(None);
        let began = Instant::now();
        let shown = follow(watch, state("waiting", "f")).await;
        assert_eq!(shown.phase, ProviderAuthPhase::Waiting);
        assert_eq!(began.elapsed(), Duration::ZERO);
    }
}
