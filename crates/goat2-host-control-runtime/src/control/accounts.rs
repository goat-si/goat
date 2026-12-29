//! The accounts of a provider: provider.use and the account fields of provider.update. The machine that owns the
//! accounts applies each edit, here through its own command and elsewhere over Pen 2.

use goat2_contracts::{
    AccountClosedReason, ClientFrame, MachineRef, ProviderAccountEdit, ProviderAccounts,
    ProviderInstanceId, ServerProviderAuthStatus, ServerProviderEntry,
};
use serde_json::{Map, Value, json};

use super::provider::validate_instance_id;
use super::remote_settings;
use crate::api::{
    Caller, ErrorCode, ProviderUpdateArgs, ProviderUseArgs, SurfaceError, SurfaceResult, WsHost,
};
use crate::core::Host;
use crate::providers::mcp_list::{mask_emails, mask_emails_in};

/// Applies one edit on machine, None for this one. The caller holds the approval.
pub async fn apply(
    host: &Host,
    machine: Option<&MachineRef>,
    client_request_id: String,
    driver: &str,
    edit: ProviderAccountEdit,
) -> Result<ProviderAccounts, SurfaceResult> {
    if let Some(machine) = machine {
        return Box::pin(remote_settings::patch_remote_provider_accounts(
            host,
            machine,
            client_request_id,
            driver.to_owned(),
            edit,
        ))
        .await;
    }
    let frame = ClientFrame::PatchProviderAccounts {
        req_id: "mcp".to_owned(),
        client_request_id,
        driver: driver.to_owned(),
        edit,
        machine: None,
    };
    let value = WsHost::command(host, frame)
        .await
        .map_err(|error| crate::control::command_error_to_surface(host, error))?;
    value.provider_accounts.map(|a| *a).ok_or_else(|| {
        SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The account change returned no accounts.",
            false,
        )
    })
}

/// The account edits of a provider.update, each with the field it is from. The one most likely to be refused is
/// first, so a refusal most often leaves everything as it was.
pub(super) fn edits_of(args: &ProviderUpdateArgs) -> Vec<(&'static str, ProviderAccountEdit)> {
    let instance_id = ProviderInstanceId::new(args.instance_id.clone());
    let mut edits = Vec::new();
    if let Some(order) = &args.account_order {
        let instance_ids = order.iter().cloned().map(ProviderInstanceId::new).collect();
        edits.push((
            "accountOrder",
            ProviderAccountEdit::SetOrder { instance_ids },
        ));
    }
    if let Some(name) = &args.display_name {
        edits.push((
            "displayName",
            ProviderAccountEdit::SetDisplayName {
                instance_id: instance_id.clone(),
                display_name: name.trim().to_owned(),
            },
        ));
    }
    if let Some(paused) = args.paused {
        edits.push((
            "paused",
            ProviderAccountEdit::SetPaused {
                instance_id,
                paused,
            },
        ));
    }
    edits
}

/// Whether the outcome of a failed step is unknown, so it may have been applied.
pub(super) fn may_have_run(error: &SurfaceError) -> bool {
    error.code == ErrorCode::UnknownOutcome
        || error.reason == "unknown_outcome"
        || error.code == ErrorCode::Timeout
}

/// An error after an earlier step of the same call was applied: it must not say that nothing ran, or let the
/// caller's key go.
pub(super) fn keep_key(error: &mut SurfaceError, remote: bool) {
    let class = goat2_host_ports::mcp::failure_classes::class_of(&error.reason);
    let Some(class) = class.filter(|class| class.nothing_ran || class.releases_key) else {
        return;
    };
    let transient = matches!(
        class.code,
        ErrorCode::Unavailable
            | ErrorCode::Timeout
            | ErrorCode::ResourceExhausted
            | ErrorCode::Internal
    );
    let (code, reason) = match (transient, remote) {
        (true, true) => (ErrorCode::Unavailable, "host_unavailable"),
        (true, false) => (ErrorCode::Unavailable, "unavailable"),
        (false, true) => (ErrorCode::FailedPrecondition, "remote_refused"),
        (false, false) => (ErrorCode::FailedPrecondition, "partially_applied"),
    };
    error.code = code;
    error.reason = reason.to_owned();
    error.retryable = false;
}

/// How far a call with several fields came.
pub(super) struct Progress<'a> {
    pub(super) instance_id: &'a str,
    pub(super) machine: Option<&'a MachineRef>,
    /// Every field of the call in the order they are applied.
    pub(super) fields: Vec<&'static str>,
    /// How many of them were applied.
    pub(super) done: usize,
}

impl Progress<'_> {
    /// The answer when the next step, which sets the next failing fields, failed.
    pub(super) fn stopped(&self, host: &Host, failing: usize, res: SurfaceResult) -> SurfaceResult {
        let SurfaceResult::Error { mut error } = res else {
            return res;
        };
        if self.done == 0 {
            return SurfaceResult::Error { error };
        }
        let cause = error.reason.clone();
        let unknown = may_have_run(&error);
        keep_key(&mut error, self.machine.is_some());
        let (applied, rest) = self.fields.split_at(self.done);
        let applied_to = self
            .machine
            .map(|m| format!(" on {}", remote_settings::safe_machine_label(m)))
            .unwrap_or_default();
        let state = if unknown {
            "has an unknown outcome"
        } else {
            "was not applied"
        };
        error.message = format!(
            "{} of '{}' was applied{applied_to}, and {} {state}: {}",
            applied.join(" and "),
            self.instance_id,
            rest[..failing].join(" and "),
            error.message
        );
        let outcome = |n: usize| match n {
            n if n < self.done => json!(true),
            n if n < self.done + failing && unknown => json!("unknown"),
            _ => json!(false),
        };
        let outcomes: Map<String, Value> = self
            .fields
            .iter()
            .enumerate()
            .map(|(n, field)| ((*field).to_owned(), outcome(n)))
            .collect();
        let mut details = json!({
            "partialSideEffect": true,
            "applied": outcomes,
            "instanceId": self.instance_id,
            "cause": cause,
        });
        if let Some(machine) = self.machine {
            details["machine"] = json!(machine);
        }
        crate::control::redact_host_value(host, &mut details);
        error.details = Some(details);
        SurfaceResult::Error { error }
    }
}

fn signed_out(entry: &ServerProviderEntry) -> bool {
    let closed = entry
        .account_health
        .as_ref()
        .and_then(|h| h.closed_reason.as_ref());
    entry.probe.auth.status == ServerProviderAuthStatus::Unauthenticated
        || matches!(
            closed,
            Some(AccountClosedReason::SignedOut | AccountClosedReason::NeedsReauth)
        )
}

/// provider.use: the account new work of a driver uses when it names none.
pub async fn use_account(host: &Host, caller: &Caller, args: ProviderUseArgs) -> SurfaceResult {
    const PATH: &str = "provider.use";
    for (field, id) in [("instanceId", &args.instance_id), ("driver", &args.driver)] {
        if !validate_instance_id(id) {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!(
                    "{field} must start with a letter and use only letters, digits, '_' or '-' (1 to 64 characters)."
                ),
                false,
            );
        }
    }
    let target = match remote_settings::resolve_target(host, args.host.as_deref()) {
        Ok(target) => target,
        Err(res) => return res,
    };
    // Read before the write lock, as provider.set_default does. The owner decides about the account; this only
    // tells whether it is signed in.
    let (entries, machine) = match target {
        Some(remote) => match remote_settings::fetch_remote_providers(host, &remote).await {
            Ok((entries, machine)) => (Some(entries), Some(machine)),
            Err(res) => return res,
        },
        None => {
            let ready = host.providers_ready(crate::providers::FIRST_LIST_WAIT);
            (ready.await, None)
        }
    };
    let gate_target = machine.as_ref().map(remote_settings::gate_target);
    let _fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        gate_target.as_deref(),
    )
    .await
    {
        Ok(guard) => guard,
        Err(res) => return res,
    };
    let edit = ProviderAccountEdit::SetDefault {
        instance_id: ProviderInstanceId::new(args.instance_id.clone()),
        expected: None,
    };
    let key = crate::control::command_key(caller, PATH, &args.client_request_id);
    let accounts = match apply(host, machine.as_ref(), key, &args.driver, edit).await {
        Ok(accounts) => accounts,
        Err(res) => return res,
    };
    let entry = entries
        .iter()
        .flatten()
        .find(|entry| entry.instance_id.as_str() == args.instance_id);
    let mut out = json!({
        "driver": args.driver,
        "instanceId": args.instance_id,
        "defaultInstanceId": accounts.default_instance_id,
        "alias": entry.and_then(|e| e.display_name.as_deref()).map(mask_emails),
        "authStatus": entry.map(|e| &e.probe.auth.status),
    });
    if let Some(count) = accounts.affected_threads {
        out["affectedThreads"] = json!(count);
    }
    if entry.is_some_and(signed_out) {
        out["note"] = json!(format!(
            "{} is signed out. New work skips it until it is signed in.",
            args.instance_id
        ));
    }
    if let Some(machine) = &machine {
        out["machine"] = json!(machine);
    }
    crate::control::redact_host_value(host, &mut out);
    mask_emails_in(&mut out);
    SurfaceResult::ok(out)
}
