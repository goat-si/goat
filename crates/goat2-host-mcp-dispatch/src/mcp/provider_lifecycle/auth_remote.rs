//! Explicitly separated **Remote machine** (`host == Some(remote)` over Pen 2) provider
//! authentication adapter.
//!
//! Security boundary:
//! - Target `:host` runs headless `ProviderAuthStart` (`UiProviderFlow`); long-lived access tokens,
//!   refresh tokens, PKCE verifiers, and static API keys NEVER cross Pen 2.
//! - `provider.auth_respond` over Pen 2 rejects `secret_ref` / `terminal_secret_ref` with
//!   `remote_api_key_local_only`, permitting ONLY `callback_secret_ref` (backed by a
//!   `SecretRequestKind::Code` ref validated against the active remote flow BEFORE transmission)
//!   and non-secret `browser_consent`.
//! - Full OAuth URLs stay in the Home human/browser-only channel (opened via local browser or
//!   explicit single-call-approved argv-free `aside repl --file -`); model context receives ONLY
//!   `authorizationOrigin` and fixed safe phase descriptions.

use std::collections::BTreeMap;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, MachineRef, ProviderAuthBrowserAction, ProviderAuthInteraction, ProviderAuthPhase,
    ProviderAuthResponse, ProviderAuthState, ProviderInstanceId, ServerProviderEntry,
    SignInCallbackUrl,
};
use goat2_host_ports::mcp::provider_lifecycle::{
    ProviderAuthRespondArgs, ProviderLoginArgs, ProviderLogoutArgs,
    validate_remote_oauth_callback_value,
};
use goat2_host_secrets::requests::{SecretRef, UseError};
use serde_json::json;
use tokio::time::Instant;

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;

use super::audit_lifecycle;
use super::auth_shared::{
    PageWait, await_page, extract_validated_auth_url, launch_aside_human_handoff,
    note_page_timed_out, open_local_browser, project_auth_state, refused_without_aside,
    same_sign_in,
};
use super::check_wait;
use super::handoff_receiver;

/// How often the other machine is asked whether the page is there.
const ASK_EVERY: Duration = Duration::from_secs(1);

/// Asks another machine about a sign-in there until it shows its page, no page can follow, or wait is over. Only an answer
/// decides: a read that fails is tried again.
pub(super) async fn until_page_on(
    host: &Host,
    machine: &MachineRef,
    mut state: ProviderAuthState,
    wait: Duration,
) -> PageWait {
    let until = Instant::now() + wait;
    loop {
        let list = crate::control::remote_settings::fetch_remote_providers(host, machine);
        let Ok(list) = tokio::time::timeout_at(until, Box::pin(list)).await else {
            return PageWait::TimedOut(state);
        };
        if let Ok((entries, _)) = list
            && let Some(now) = same_sign_in(&entries, &state)
        {
            state = now;
            if let Some(decided) = PageWait::decided(&state) {
                return decided;
            }
        }
        if Instant::now() + ASK_EVERY >= until {
            return PageWait::TimedOut(state);
        }
        tokio::time::sleep(ASK_EVERY).await;
    }
}

#[allow(
    clippy::result_large_err,
    reason = "SurfaceResult is the crate-wide MCP response envelope returned by handlers"
)]
fn find_remote_entry<'a>(
    entries: &'a [ServerProviderEntry],
    instance_id: &str,
) -> Result<&'a ServerProviderEntry, SurfaceResult> {
    entries
        .iter()
        .find(|e| e.instance_id.as_str() == instance_id)
        .ok_or_else(|| {
            SurfaceResult::err(
                ErrorCode::NotFound,
                "provider_not_found",
                format!("Provider instance '{instance_id}' was not found on the remote host."),
                false,
            )
        })
}

pub(super) async fn handle_login(
    host: &Host,
    caller: &Caller,
    args: ProviderLoginArgs,
    remote: MachineRef,
) -> SurfaceResult {
    const PATH: &str = "provider.login";
    let action = args.action.as_deref().unwrap_or("start");
    let handoff = args.handoff.as_deref().unwrap_or("auto");

    let (entries, actual_machine) =
        match crate::control::remote_settings::fetch_remote_providers(host, &remote).await {
            Ok(v) => v,
            Err(res) => return res,
        };
    let entry = match find_remote_entry(&entries, &args.instance_id) {
        Ok(e) => e.clone(),
        Err(res) => return res,
    };

    if action == "status" {
        if let Some(flow) = &entry.auth_flow {
            let origin = extract_validated_auth_url(&entry.driver, flow, true)
                .ok()
                .flatten()
                .map(|v| v.origin);
            let mut answer = project_auth_state(
                host,
                flow,
                &entry.driver,
                true,
                Some(&actual_machine),
                origin.as_deref(),
                false,
                handoff,
            );
            let receivers = handoff_receiver::for_host(host);
            if !matches!(
                flow.phase,
                ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting
            ) && let Some(flow_id) = flow.flow_id.as_deref()
            {
                // The sign-in is over or being checked, also when it was ended in a window: no callback follows.
                receivers.stop(&actual_machine, &args.instance_id, Some(flow_id));
            }
            if let Some(callback) = receivers.seen(&actual_machine, flow) {
                callback.note(&mut answer);
            }
            return SurfaceResult::ok(answer);
        }
        return SurfaceResult::ok(json!({
            "mode": "remote",
            "machine": actual_machine,
            "instanceId": entry.instance_id.as_str(),
            "driver": entry.driver,
            "phase": ProviderAuthPhase::Idle,
            "authStatus": entry.probe.auth.status,
            "loginState": entry.probe.auth.login_state,
        }));
    }

    let for_aside = action == "start" && handoff == "aside";
    if for_aside && entry.driver == "acpRegistry" {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "aside_unsupported_for_registry",
            "Aside handoff is only supported for allowlisted first-party providers.",
            false,
        );
    }

    let gate_target = if for_aside {
        format!("aside:{}:{}", actual_machine.node_id, args.instance_id)
    } else {
        crate::control::remote_settings::gate_target(&actual_machine)
    };
    let fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        Some(&gate_target),
    )
    .await
    {
        Ok(g) => g,
        Err(res) => return res,
    };
    if for_aside && let Some(refused) = refused_without_aside() {
        return refused;
    }

    let key = crate::control::command_key(caller, PATH, &args.client_request_id);
    let frame = match action {
        "start" => ClientFrame::ProviderAuthStart {
            req_id: "mcp".to_owned(),
            client_request_id: key,
            instance_id: ProviderInstanceId::new(args.instance_id.clone()),
            method_id: args.method_id.clone(),
            machine: None,
        },
        "cancel" => ClientFrame::ProviderAuthCancel {
            req_id: "mcp".to_owned(),
            client_request_id: key,
            instance_id: ProviderInstanceId::new(args.instance_id.clone()),
            flow_id: args.flow_id.clone().unwrap_or_default(),
            machine: None,
        },
        _ => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_action",
                "action must be start, status, or cancel",
                false,
            );
        }
    };

    let receivers = handoff_receiver::for_host(host);
    if action == "cancel"
        && let Some(flow_id) = args.flow_id.as_deref()
    {
        receivers.stop(&actual_machine, &args.instance_id, Some(flow_id));
    }
    let (value, machine) =
        match crate::control::remote_settings::call_remote(host, &actual_machine, frame).await {
            Ok(v) => v,
            Err(res) => {
                audit_lifecycle(
                    host,
                    caller,
                    PATH,
                    Some(&actual_machine),
                    &args.instance_id,
                    "error",
                    json!({ "loginAction": action, "handoff": handoff }),
                );
                return res;
            }
        };
    let Some(mut state) = value
        .get("authState")
        .and_then(|v| serde_json::from_value::<ProviderAuthState>(v.clone()).ok())
    else {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "invalid_remote_response",
            "Remote host did not return a valid authState.",
            false,
        );
    };

    let mut fenced = Some(fenced);
    let mut page_timed_out = false;
    if for_aside && PageWait::decided(&state).is_none() {
        // The provider shows its page later. Other calls of the run go on meanwhile.
        drop(fenced.take());
        let target = Some(gate_target.as_str());
        match await_page(host, caller, target, Some(&machine), state).await {
            Ok(awaited) => {
                state = awaited.state;
                fenced = awaited.fenced;
                page_timed_out = awaited.timed_out;
            }
            Err(refused) => return refused,
        }
    }

    let validated = match extract_validated_auth_url(&entry.driver, &state, true) {
        Ok(v) => v,
        Err(reason) => {
            audit_lifecycle(
                host,
                caller,
                PATH,
                Some(&machine),
                &args.instance_id,
                "untrusted_auth_url",
                json!({ "driver": entry.driver }),
            );
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "untrusted_auth_url",
                reason,
                false,
            );
        }
    };

    let mut browser_opened = false;
    let mut callback = None;
    if action == "start"
        && fenced.is_some()
        && matches!(
            state.phase,
            ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting
        )
        && let Some(ref valid_url) = validated
    {
        if handoff == "aside" {
            // The browser comes back to this machine, so it listens before the page opens.
            let listening = receivers.listen(host, caller, &actual_machine, &state, valid_url);
            callback = listening.await;
            if !callback.is_some_and(handoff_receiver::Callback::is_replay) {
                if let Err(res) = launch_aside_human_handoff(valid_url).await {
                    receivers.launch_failed(&actual_machine, &state, &res);
                    return res;
                }
                browser_opened = true;
            }
        } else if matches!(handoff, "auto" | "browser") && entry.driver != "acpRegistry" {
            browser_opened = open_local_browser(valid_url).is_ok();
        }
    }

    audit_lifecycle(
        host,
        caller,
        PATH,
        Some(&machine),
        &args.instance_id,
        "ok",
        json!({
            "loginAction": action,
            "handoff": handoff,
            "browserOpened": browser_opened,
            "pageTimedOut": page_timed_out,
            "callbackListening": callback == Some(handoff_receiver::Callback::Listening),
            "phase": state.phase,
        }),
    );
    // The check of the account runs in the background, so the run's lock is not needed for the wait.
    drop(fenced);
    let state = check_wait::on_machine(host, &machine, state).await;
    if let Some(refused) = check_wait::duplicate_account(host, &state, Some(&machine)) {
        audit_lifecycle(
            host,
            caller,
            PATH,
            Some(&machine),
            &args.instance_id,
            "duplicate_account",
            json!({}),
        );
        return refused;
    }
    let mut answer = project_auth_state(
        host,
        &state,
        &entry.driver,
        true,
        Some(&machine),
        validated.as_ref().map(|v| v.origin.as_str()),
        browser_opened,
        handoff,
    );
    if page_timed_out {
        note_page_timed_out(&mut answer);
    }
    if let Some(callback) = callback {
        callback.note(&mut answer);
    }
    SurfaceResult::ok(answer)
}

pub(super) async fn handle_auth_respond(
    host: &Host,
    caller: &Caller,
    args: ProviderAuthRespondArgs,
    remote: MachineRef,
) -> SurfaceResult {
    const PATH: &str = "provider.auth_respond";

    // Strict Pen 2 credential boundary: static API keys / terminal secrets NEVER cross in plaintext.
    // Permitted strictly via secret_envelopes/2 + provider_secret_envelope/1 + Pen Lock;
    // otherwise refused with remote_api_key_local_only or downgrade_refused (checked before
    // any remote provider fetch so Pen-Lock-off hosts fail closed with zero network traffic).
    if matches!(
        args.response_kind.as_str(),
        "secret_ref" | "terminal_secret_ref"
    ) {
        return super::auth_remote_secret::handle_sealed_remote_secret(host, caller, args, remote)
            .await;
    }

    let (entries, actual_machine) =
        match crate::control::remote_settings::fetch_remote_providers(host, &remote).await {
            Ok(v) => v,
            Err(res) => return res,
        };
    let entry = match find_remote_entry(&entries, &args.instance_id) {
        Ok(e) => e.clone(),
        Err(res) => return res,
    };

    let gate_target = crate::control::remote_settings::gate_target(&actual_machine);
    let fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        Some(&gate_target),
    )
    .await
    {
        Ok(g) => g,
        Err(res) => return res,
    };

    let key = crate::control::command_key(caller, PATH, &args.client_request_id);
    let instance_id = ProviderInstanceId::new(args.instance_id.clone());

    let frame = match args.response_kind.as_str() {
        "browser_consent" => {
            let action = match args.browser_action.as_deref() {
                Some("accept") => ProviderAuthBrowserAction::Accept,
                Some("decline") => ProviderAuthBrowserAction::Decline,
                _ => {
                    return SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "browserAction must be 'accept' or 'decline'",
                        false,
                    );
                }
            };
            ClientFrame::ProviderAuthRespond {
                req_id: "mcp".to_owned(),
                client_request_id: key,
                instance_id,
                flow_id: args.flow_id.clone(),
                interaction_id: args.interaction_id.clone().unwrap_or_default(),
                response: ProviderAuthResponse::Browser { action },
                machine: None,
            }
        }
        "callback_secret_ref" => {
            // Bind strictly to an active waiting OAuth flow on the remote host BEFORE consuming ref.
            let Some(active_flow) = entry.auth_flow.as_ref().filter(|f| {
                f.flow_id.as_deref() == Some(args.flow_id.as_str())
                    && matches!(
                        f.phase,
                        ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting
                    )
            }) else {
                return SurfaceResult::err(
                    ErrorCode::NotFound,
                    "flow_not_found",
                    format!(
                        "No active sign-in flow '{}' for '{}' on the remote host.",
                        args.flow_id, args.instance_id
                    ),
                    false,
                );
            };
            let accepts_callback = handoff_receiver::takes_callback_url(active_flow);
            let is_code_credentials = matches!(
                active_flow.interaction.as_ref().and_then(Option::as_ref),
                Some(ProviderAuthInteraction::Credentials { fields, .. })
                    if fields.len() == 1 && fields[0].name == "code"
            );
            if !accepts_callback && !is_code_credentials {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "remote_api_key_local_only",
                    "The active remote flow does not accept an OAuth callback or one-shot code.",
                    false,
                );
            }

            let Some(secrets) = host.secret_requests() else {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "secrets_unavailable",
                    "SecretRequests service is not available on this host.",
                    false,
                );
            };
            let raw_ref = args.secret_ref.clone().unwrap_or_default();
            // require_code_kind = true: refuses generic Secret refs so an API key cannot be
            // relabeled as callback_secret_ref!
            let validated_val = match secrets
                .consume_provider_auth_secret_if(
                    &SecretRef::new(raw_ref),
                    &caller.thread_id,
                    true,
                    |val| {
                        validate_remote_oauth_callback_value(accepts_callback, val)?;
                        Ok::<String, &'static str>(val.trim().to_owned())
                    },
                )
                .await
            {
                Ok(v) => v,
                Err(UseError::Fill(msg)) => {
                    return SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_oauth_callback",
                        msg,
                        false,
                    );
                }
                Err(UseError::Secret(_)) => {
                    return SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_secret_ref",
                        "Remote callback_secret_ref requires an active SecretInput kind:'code' ref from this thread.",
                        false,
                    );
                }
            };

            if accepts_callback {
                let callback_url: SignInCallbackUrl =
                    match serde_json::from_value(json!(validated_val)) {
                        Ok(u) => u,
                        Err(_) => {
                            return SurfaceResult::err(
                                ErrorCode::InvalidRequest,
                                "invalid_oauth_callback",
                                "Callback URL is invalid.",
                                false,
                            );
                        }
                    };
                ClientFrame::ProviderAuthComplete {
                    req_id: "mcp".to_owned(),
                    client_request_id: key,
                    instance_id,
                    flow_id: args.flow_id.clone(),
                    callback_url,
                    machine: None,
                }
            } else {
                let interaction_id = match active_flow.interaction.as_ref().and_then(Option::as_ref)
                {
                    Some(ProviderAuthInteraction::Credentials { id, .. }) => id.clone(),
                    _ => args.interaction_id.clone().unwrap_or_default(),
                };
                let mut values = BTreeMap::new();
                values.insert("code".to_owned(), validated_val);
                ClientFrame::ProviderAuthRespond {
                    req_id: "mcp".to_owned(),
                    client_request_id: key,
                    instance_id,
                    flow_id: args.flow_id.clone(),
                    interaction_id,
                    response: ProviderAuthResponse::Credentials { values },
                    machine: None,
                }
            }
        }
        _ => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "unsupported responseKind",
                false,
            );
        }
    };

    if args.response_kind == "callback_secret_ref" {
        // The person gives the callback by hand, so none is awaited here any more.
        let receivers = handoff_receiver::for_host(host);
        receivers.stop(&actual_machine, &args.instance_id, Some(&args.flow_id));
    }
    let (value, machine) =
        match crate::control::remote_settings::call_remote(host, &actual_machine, frame).await {
            Ok(v) => v,
            Err(res) => {
                audit_lifecycle(
                    host,
                    caller,
                    PATH,
                    Some(&actual_machine),
                    &args.instance_id,
                    "error",
                    json!({ "responseKind": args.response_kind }),
                );
                return res;
            }
        };
    let Some(state) = value
        .get("authState")
        .and_then(|v| serde_json::from_value::<ProviderAuthState>(v.clone()).ok())
    else {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "invalid_remote_response",
            "Remote host did not return a valid authState.",
            false,
        );
    };
    audit_lifecycle(
        host,
        caller,
        PATH,
        Some(&machine),
        &args.instance_id,
        "ok",
        json!({ "responseKind": args.response_kind, "phase": state.phase }),
    );
    // The check of the account runs in the background, so the run's lock is not needed for the wait.
    drop(fenced);
    let state = check_wait::on_machine(host, &machine, state).await;
    if let Some(refused) = check_wait::duplicate_account(host, &state, Some(&machine)) {
        audit_lifecycle(
            host,
            caller,
            PATH,
            Some(&machine),
            &args.instance_id,
            "duplicate_account",
            json!({}),
        );
        return refused;
    }
    SurfaceResult::ok(project_auth_state(
        host,
        &state,
        &entry.driver,
        true,
        Some(&machine),
        None,
        false,
        "secret_input",
    ))
}

pub(super) async fn handle_logout(
    host: &Host,
    caller: &Caller,
    args: ProviderLogoutArgs,
    remote: MachineRef,
) -> SurfaceResult {
    const PATH: &str = "provider.logout";
    let gate_target = format!(
        "instance:{}|{}",
        args.instance_id,
        crate::control::remote_settings::gate_target(&remote)
    );
    let _fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        Some(&gate_target),
    )
    .await
    {
        Ok(g) => g,
        Err(res) => return res,
    };
    let frame = ClientFrame::ProviderAuthLogout {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        instance_id: ProviderInstanceId::new(args.instance_id.clone()),
        machine: None,
    };
    handoff_receiver::for_host(host).stop(&remote, &args.instance_id, None);
    let (value, machine) =
        match crate::control::remote_settings::call_remote(host, &remote, frame).await {
            Ok(v) => v,
            Err(res) => {
                audit_lifecycle(
                    host,
                    caller,
                    PATH,
                    Some(&remote),
                    &args.instance_id,
                    "error",
                    json!({}),
                );
                return res;
            }
        };
    audit_lifecycle(
        host,
        caller,
        PATH,
        Some(&machine),
        &args.instance_id,
        "ok",
        json!({}),
    );
    if let Some(state) = value
        .get("authState")
        .and_then(|v| serde_json::from_value::<ProviderAuthState>(v.clone()).ok())
    {
        return SurfaceResult::ok(project_auth_state(
            host,
            &state,
            "unknown",
            true,
            Some(&machine),
            None,
            false,
            "none",
        ));
    }
    SurfaceResult::ok(json!({
        "mode": "remote",
        "machine": machine,
        "instanceId": args.instance_id,
        "phase": ProviderAuthPhase::Idle,
        "message": "Provider signed out on the remote host.",
    }))
}
