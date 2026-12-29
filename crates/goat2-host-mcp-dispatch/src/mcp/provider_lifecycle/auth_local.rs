//! Explicitly separated **Local machine** (`host == None`) provider authentication adapter.
//!
//! Uses GOAT's validated local browser opener + `SecretInput` (`SecretRequests`) flowing directly
//! into local `ProviderAuthRespond` / `ProviderAuthComplete` with zero raw secrets or full OAuth
//! URLs entering model context.

use std::collections::BTreeMap;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, ProviderAuthBrowserAction, ProviderAuthPhase, ProviderAuthResponse,
    ProviderAuthState, ProviderInstanceId, SignInCallbackUrl,
};
use goat2_host_ports::mcp::provider_lifecycle::{
    ProviderAuthRespondArgs, ProviderLoginArgs, ProviderLogoutArgs,
};
use goat2_host_secrets::requests::{SecretRef, UseError};
use serde_json::json;
use tokio::time::Instant;

use crate::api::{Caller, ErrorCode, SurfaceResult, WsHost};
use crate::core::Host;

use super::audit_lifecycle;
use super::auth_shared::{
    PageWait, await_page, extract_validated_auth_url, launch_aside_human_handoff,
    note_page_timed_out, open_local_browser, project_auth_state, refused_without_aside,
    same_sign_in,
};
use super::check_wait;

/// Follows a sign-in on this machine in the list of providers until it shows its page, no page can follow, or wait is over.
pub(super) async fn until_page_here(
    host: &Host,
    mut state: ProviderAuthState,
    wait: Duration,
) -> PageWait {
    let mut list = WsHost::watch_providers(host);
    let until = Instant::now() + wait;
    loop {
        let now = list
            .borrow_and_update()
            .as_deref()
            .and_then(|entries| same_sign_in(entries, &state));
        if let Some(now) = now {
            state = now;
            if let Some(decided) = PageWait::decided(&state) {
                return decided;
            }
        }
        match tokio::time::timeout_at(until, list.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) | Err(_) => return PageWait::TimedOut(state),
        }
    }
}

#[allow(
    clippy::result_large_err,
    reason = "SurfaceResult is the crate-wide MCP response envelope returned by handlers"
)]
fn lookup_local_driver(host: &Host, instance_id: &str) -> Result<String, SurfaceResult> {
    let entries = host.provider_registry().current().ok_or_else(|| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "providers_unavailable",
            "Provider checks are still running; call again in a minute.",
            true,
        )
    })?;
    entries
        .into_iter()
        .find(|e| e.instance_id.as_str() == instance_id)
        .map(|e| e.driver)
        .ok_or_else(|| {
            SurfaceResult::err(
                ErrorCode::NotFound,
                "provider_not_found",
                format!("Provider instance '{instance_id}' was not found."),
                false,
            )
        })
}

pub(super) async fn handle_login(
    host: &Host,
    caller: &Caller,
    args: ProviderLoginArgs,
) -> SurfaceResult {
    const PATH: &str = "provider.login";
    let action = args.action.as_deref().unwrap_or("start");
    let handoff = args.handoff.as_deref().unwrap_or("auto");

    let _ = host
        .providers_ready(crate::providers::FIRST_LIST_WAIT)
        .await;

    if action == "status" {
        let Some(entries) = host.provider_registry().current() else {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "providers_unavailable",
                "Provider checks are still running; call again in a minute.",
                true,
            );
        };
        let Some(entry) = entries
            .into_iter()
            .find(|e| e.instance_id.as_str() == args.instance_id)
        else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "provider_not_found",
                format!("Provider instance '{}' was not found.", args.instance_id),
                false,
            );
        };
        if let Some(flow) = &entry.auth_flow {
            let origin = extract_validated_auth_url(&entry.driver, flow, false)
                .ok()
                .flatten()
                .map(|v| v.origin);
            return SurfaceResult::ok(project_auth_state(
                host,
                flow,
                &entry.driver,
                false,
                None,
                origin.as_deref(),
                false,
                handoff,
            ));
        }
        return SurfaceResult::ok(json!({
            "mode": "local",
            "instanceId": entry.instance_id.as_str(),
            "driver": entry.driver,
            "phase": ProviderAuthPhase::Idle,
            "authStatus": entry.probe.auth.status,
            "loginState": entry.probe.auth.login_state,
        }));
    }

    let for_aside = action == "start" && handoff == "aside";
    let gate_target = if for_aside {
        Some(format!("aside:local:{}", args.instance_id))
    } else {
        None
    };
    let fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        gate_target.as_deref(),
    )
    .await
    {
        Ok(g) => g,
        Err(res) => return res,
    };
    let driver = match lookup_local_driver(host, &args.instance_id) {
        Ok(d) => d,
        Err(res) => return res,
    };
    if for_aside && driver == "acpRegistry" {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "aside_unsupported_for_registry",
            "Aside handoff is only supported for allowlisted first-party providers.",
            false,
        );
    }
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

    let value = match WsHost::command(host, frame).await {
        Ok(v) => v,
        Err(err) => {
            audit_lifecycle(
                host,
                caller,
                PATH,
                None,
                &args.instance_id,
                "error",
                json!({ "loginAction": action, "handoff": handoff }),
            );
            return crate::control::command_error_to_surface(host, err);
        }
    };
    let Some(mut state) = value.auth_state.map(|state| *state) else {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "missing_auth_state",
            "Host did not return an auth state.",
            false,
        );
    };

    let mut fenced = Some(fenced);
    let mut page_timed_out = false;
    if for_aside && PageWait::decided(&state).is_none() {
        // The provider shows its page later. Other calls of the run go on meanwhile.
        drop(fenced.take());
        let target = gate_target.as_deref();
        match await_page(host, caller, target, None, state).await {
            Ok(awaited) => {
                state = awaited.state;
                fenced = awaited.fenced;
                page_timed_out = awaited.timed_out;
            }
            Err(refused) => return refused,
        }
    }

    let validated = match extract_validated_auth_url(&driver, &state, false) {
        Ok(v) => v,
        Err(reason) => {
            audit_lifecycle(
                host,
                caller,
                PATH,
                None,
                &args.instance_id,
                "untrusted_auth_url",
                json!({ "driver": driver }),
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
    if action == "start"
        && fenced.is_some()
        && matches!(
            state.phase,
            ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting
        )
        && let Some(ref valid_url) = validated
    {
        if handoff == "aside" {
            // No callback listener here: the provider's own program has it (see handoff_receiver).
            if let Err(res) = launch_aside_human_handoff(valid_url).await {
                return res;
            }
            browser_opened = true;
        } else if matches!(handoff, "auto" | "browser") && driver != "acpRegistry" {
            browser_opened = open_local_browser(valid_url).is_ok();
        }
    }

    audit_lifecycle(
        host,
        caller,
        PATH,
        None,
        &args.instance_id,
        "ok",
        json!({
            "loginAction": action,
            "handoff": handoff,
            "browserOpened": browser_opened,
            "pageTimedOut": page_timed_out,
            "phase": state.phase,
        }),
    );
    // The check of the account runs in the background, so the run's lock is not needed for the wait.
    drop(fenced);
    let state = check_wait::on_this_machine(host, state).await;
    if let Some(refused) = check_wait::duplicate_account(host, &state, None) {
        audit_lifecycle(
            host,
            caller,
            PATH,
            None,
            &args.instance_id,
            "duplicate_account",
            json!({}),
        );
        return refused;
    }
    let mut answer = project_auth_state(
        host,
        &state,
        &driver,
        false,
        None,
        validated.as_ref().map(|v| v.origin.as_str()),
        browser_opened,
        handoff,
    );
    if page_timed_out {
        note_page_timed_out(&mut answer);
    }
    SurfaceResult::ok(answer)
}

fn map_secret_use_error(err: UseError<&'static str>) -> SurfaceResult {
    match err {
        UseError::Fill(msg) => SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_secret_value",
            msg,
            false,
        ),
        UseError::Secret(_) => SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_secret_ref",
            "secretRef is unavailable, expired, or not permitted for provider authentication.",
            false,
        ),
    }
}

pub(super) async fn handle_auth_respond(
    host: &Host,
    caller: &Caller,
    args: ProviderAuthRespondArgs,
) -> SurfaceResult {
    const PATH: &str = "provider.auth_respond";
    let _ = host
        .providers_ready(crate::providers::FIRST_LIST_WAIT)
        .await;
    let fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(g) => g,
            Err(res) => return res,
        };
    let driver = match lookup_local_driver(host, &args.instance_id) {
        Ok(d) => d,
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
            let Some(secrets) = host.secret_requests() else {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "secrets_unavailable",
                    "SecretRequests service is not available on this host.",
                    false,
                );
            };
            let secret_ref = SecretRef::new(args.secret_ref.clone().unwrap_or_default());
            let secret_val = match secrets
                .consume_provider_auth_secret_if(&secret_ref, &caller.thread_id, false, |val| {
                    let t = val.trim();
                    if t.is_empty() || t.encode_utf16().count() > 16_384 {
                        Err("callback/code value is empty or too long")
                    } else {
                        Ok(t.to_owned())
                    }
                })
                .await
            {
                Ok(v) => v,
                Err(err) => return map_secret_use_error(err),
            };
            if let Some(interaction_id) = args
                .interaction_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                let mut values = BTreeMap::new();
                values.insert(
                    args.field_name.clone().unwrap_or_else(|| "code".to_owned()),
                    secret_val,
                );
                ClientFrame::ProviderAuthRespond {
                    req_id: "mcp".to_owned(),
                    client_request_id: key,
                    instance_id,
                    flow_id: args.flow_id.clone(),
                    interaction_id: interaction_id.to_owned(),
                    response: ProviderAuthResponse::Credentials { values },
                    machine: None,
                }
            } else {
                let callback_url: SignInCallbackUrl =
                    match serde_json::from_value(json!(secret_val)) {
                        Ok(u) => u,
                        Err(_) => {
                            return SurfaceResult::err(
                                ErrorCode::InvalidRequest,
                                "invalid_callback_url",
                                "Callback URL is not valid.",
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
            }
        }
        "secret_ref" => {
            let Some(secrets) = host.secret_requests() else {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "secrets_unavailable",
                    "SecretRequests service is not available on this host.",
                    false,
                );
            };
            let mut values = BTreeMap::new();
            if let Some(map) = &args.secret_refs {
                for (field, raw_ref) in map {
                    let secret_ref = SecretRef::new(raw_ref.clone());
                    let val = match secrets
                        .consume_provider_auth_secret_if(
                            &secret_ref,
                            &caller.thread_id,
                            false,
                            |v| {
                                if v.trim().is_empty() {
                                    Err("secret value must not be empty")
                                } else {
                                    Ok(v.to_owned())
                                }
                            },
                        )
                        .await
                    {
                        Ok(v) => v,
                        Err(err) => return map_secret_use_error(err),
                    };
                    values.insert(field.clone(), val);
                }
            } else if let Some(raw_ref) = &args.secret_ref {
                let secret_ref = SecretRef::new(raw_ref.clone());
                let val = match secrets
                    .consume_provider_auth_secret_if(&secret_ref, &caller.thread_id, false, |v| {
                        if v.trim().is_empty() {
                            Err("secret value must not be empty")
                        } else {
                            Ok(v.to_owned())
                        }
                    })
                    .await
                {
                    Ok(v) => v,
                    Err(err) => return map_secret_use_error(err),
                };
                values.insert(
                    args.field_name.clone().unwrap_or_else(|| "code".to_owned()),
                    val,
                );
            }
            ClientFrame::ProviderAuthRespond {
                req_id: "mcp".to_owned(),
                client_request_id: key,
                instance_id,
                flow_id: args.flow_id.clone(),
                interaction_id: args.interaction_id.clone().unwrap_or_default(),
                response: ProviderAuthResponse::Credentials { values },
                machine: None,
            }
        }
        "terminal_secret_ref" => {
            let Some(secrets) = host.secret_requests() else {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "secrets_unavailable",
                    "SecretRequests service is not available on this host.",
                    false,
                );
            };
            let secret_ref = SecretRef::new(args.secret_ref.clone().unwrap_or_default());
            let data = match secrets
                .consume_provider_auth_secret_if(&secret_ref, &caller.thread_id, false, |v| {
                    if v.is_empty() || v.encode_utf16().count() > 4_096 {
                        Err("terminal input must be 1 to 4096 characters")
                    } else {
                        Ok(v.to_owned())
                    }
                })
                .await
            {
                Ok(v) => v,
                Err(err) => return map_secret_use_error(err),
            };
            ClientFrame::ProviderAuthRespond {
                req_id: "mcp".to_owned(),
                client_request_id: key,
                instance_id,
                flow_id: args.flow_id.clone(),
                interaction_id: args.interaction_id.clone().unwrap_or_default(),
                response: ProviderAuthResponse::Terminal { data, size: None },
                machine: None,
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

    let value = match WsHost::command(host, frame).await {
        Ok(v) => v,
        Err(err) => {
            audit_lifecycle(
                host,
                caller,
                PATH,
                None,
                &args.instance_id,
                "error",
                json!({ "responseKind": args.response_kind }),
            );
            return crate::control::command_error_to_surface(host, err);
        }
    };
    let Some(state) = value.auth_state else {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "missing_auth_state",
            "Host did not return an auth state.",
            false,
        );
    };
    audit_lifecycle(
        host,
        caller,
        PATH,
        None,
        &args.instance_id,
        "ok",
        json!({ "responseKind": args.response_kind, "phase": state.phase }),
    );
    // The check of the account runs in the background, so the run's lock is not needed for the wait.
    drop(fenced);
    let state = check_wait::on_this_machine(host, *state).await;
    if let Some(refused) = check_wait::duplicate_account(host, &state, None) {
        audit_lifecycle(
            host,
            caller,
            PATH,
            None,
            &args.instance_id,
            "duplicate_account",
            json!({}),
        );
        return refused;
    }
    SurfaceResult::ok(project_auth_state(
        host,
        &state,
        &driver,
        false,
        None,
        None,
        false,
        "secret_input",
    ))
}

pub(super) async fn handle_logout(
    host: &Host,
    caller: &Caller,
    args: ProviderLogoutArgs,
) -> SurfaceResult {
    const PATH: &str = "provider.logout";
    let _ = host
        .providers_ready(crate::providers::FIRST_LIST_WAIT)
        .await;
    let gate_target = format!("instance:{}", args.instance_id);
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
    let driver = match lookup_local_driver(host, &args.instance_id) {
        Ok(d) => d,
        Err(res) => return res,
    };
    let frame = ClientFrame::ProviderAuthLogout {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        instance_id: ProviderInstanceId::new(args.instance_id.clone()),
        machine: None,
    };
    let value = match WsHost::command(host, frame).await {
        Ok(v) => v,
        Err(err) => {
            audit_lifecycle(
                host,
                caller,
                PATH,
                None,
                &args.instance_id,
                "error",
                json!({}),
            );
            return crate::control::command_error_to_surface(host, err);
        }
    };
    audit_lifecycle(host, caller, PATH, None, &args.instance_id, "ok", json!({}));
    if let Some(state) = value.auth_state {
        return SurfaceResult::ok(project_auth_state(
            host, &state, &driver, false, None, None, false, "none",
        ));
    }
    SurfaceResult::ok(json!({
        "mode": "local",
        "instanceId": args.instance_id,
        "driver": driver,
        "phase": ProviderAuthPhase::Idle,
        "message": "Provider signed out.",
    }))
}
