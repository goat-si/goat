//! The ssh.* tools.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use super::*;

// ------------------------------------------------------------------ SSH Compatibility

pub(super) async fn handle_ssh_thread_launch(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: SshThreadLaunchArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(err_res) = check_plan_mode(host, caller, "Launching a remote thread") {
        return err_res;
    }
    if args.host.trim().is_empty() {
        return invalid_params("host must not be empty.");
    }
    if args.cwd.trim().is_empty() {
        return invalid_params("cwd must not be empty.");
    }
    if args.title.trim().is_empty() {
        return invalid_params("title must not be empty.");
    }
    let launch_args = ThreadLaunchArgs {
        capabilities: None,
        interaction_mode: None,
        title: args.title,
        host: Some(args.host),
        project_id: None,
        cwd: Some(args.cwd),
        scratch: None,
        generate_title: None,
        model_selection: None,
        runtime_mode: None,
        workspace_strategy: None,
        message: args.message,
        notify_on_completion: None,
        linked: None,
        report_delivery: None,
        client_request_id: args.client_request_id,
        bot_work_kind: args.bot_work_kind,
        attachments: None,
        parent_thread_id: None,
        job_id: None,
        job_key: None,
        session_key: None,
        job_title: None,
        agent: None,
    };
    if let Err(err) = crate::mcp::remote_dispatch::precheck_thread_launch(caller, &launch_args) {
        return err;
    }
    McpHost::thread_launch(crate::McpSurface::of(host), caller, launch_args).await
}

pub(super) async fn handle_ssh_host_list(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    if let Err(err) = serde_json::from_value::<SshHostListArgs>(args) {
        return invalid_params(err.to_string());
    }
    match McpHost::machine_status(
        crate::McpSurface::of(host),
        caller,
        MachineStatusArgs { node_id: None },
    )
    .await
    {
        SurfaceResult::Ok { value, .. } => {
            let machines = value
                .get("machines")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let this_machine = value.get("thisMachine").cloned().unwrap_or(Value::Null);
            let hosts: Vec<Value> = machines
                .iter()
                .map(|m| {
                    let machine = m.pointer("/status/machine").cloned().unwrap_or(Value::Null);
                    let node_id = machine
                        .get("nodeId")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let name = machine
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(node_id);
                    json!({
                        "host": node_id,
                        "name": name,
                        "machine": m,
                    })
                })
                .collect();
            let ssh_targets = match crate::mcp::ssh_connect::ssh_targets(host).await {
                Ok(targets) => targets,
                Err(err) => return err,
            };
            SurfaceResult::ok(json!({
                "hosts": hosts,
                "machines": machines,
                "thisMachine": this_machine,
                "sshTargets": ssh_targets,
            }))
        }
        other => other,
    }
}

pub(super) fn select_ssh_host_match(
    target: &str,
    machines: &[Value],
) -> Result<Option<Value>, Box<SurfaceResult>> {
    let exact_id: Vec<Value> = machines
        .iter()
        .filter(|m| {
            m.pointer("/status/machine/nodeId")
                .and_then(Value::as_str)
                .is_some_and(|id| id == target)
        })
        .cloned()
        .collect();
    if exact_id.len() == 1 {
        return Ok(exact_id.into_iter().next());
    }
    if exact_id.len() > 1 {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "ambiguous_host",
            format!("More than one machine matches host id '{target}'."),
            false,
        )));
    }
    let name_matches: Vec<Value> = machines
        .iter()
        .filter(|m| {
            m.pointer("/status/machine/name")
                .and_then(Value::as_str)
                .is_some_and(|n| n.eq_ignore_ascii_case(target))
        })
        .cloned()
        .collect();
    match name_matches.len() {
        0 => Ok(None),
        1 => Ok(name_matches.into_iter().next()),
        _ => Err(Box::new(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "ambiguous_host",
            format!(
                "More than one machine matches host name '{target}'; pass the exact device/node id."
            ),
            false,
        ))),
    }
}

pub(super) async fn handle_ssh_host_status(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: SshHostStatusArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let target = args.host.trim().to_owned();
    if target.is_empty() {
        return invalid_params("host must not be empty.");
    }
    let direct = McpHost::machine_status(
        crate::McpSurface::of(host),
        caller,
        MachineStatusArgs {
            node_id: Some(target.clone()),
        },
    )
    .await;
    if let SurfaceResult::Ok { value, .. } = direct {
        return SurfaceResult::ok(json!({
            "host": target,
            "status": value,
        }));
    }

    // Fall back to display-name lookup across fleet machines, failing closed with `ambiguous_host`
    // if multiple machines share the same display name.
    if let SurfaceResult::Ok { value, .. } = McpHost::machine_status(
        crate::McpSurface::of(host),
        caller,
        MachineStatusArgs { node_id: None },
    )
    .await
        && let Some(machines) = value.get("machines").and_then(Value::as_array)
    {
        match select_ssh_host_match(&target, machines) {
            Ok(Some(matched)) => {
                return SurfaceResult::ok(json!({
                    "host": target,
                    "status": {
                        "thisMachine": value.get("thisMachine").cloned().unwrap_or(Value::Null),
                        "machines": [matched],
                    },
                }));
            }
            Ok(None) => {}
            Err(ambiguous) => return *ambiguous,
        }
    }

    direct
}

fn ssh_host_prepare_payload_digest(host_alias: &str, args: &SshHostPrepareArgs) -> String {
    use sha2::{Digest, Sha256};

    fn hash_str(h: &mut Sha256, s: &str) {
        h.update((s.len() as u64).to_be_bytes());
        h.update(s.as_bytes());
    }
    fn hash_opt(h: &mut Sha256, opt: Option<&str>) {
        match opt {
            Some(s) => {
                h.update([1u8]);
                hash_str(h, s);
            }
            None => h.update([0u8]),
        }
    }

    let mut h = Sha256::new();
    h.update(b"ssh.host_prepare:v1\0");
    hash_str(&mut h, host_alias);
    hash_opt(&mut h, args.archive.as_deref());
    hash_opt(&mut h, args.binary.as_deref());
    hash_opt(&mut h, args.sha256.as_deref());
    hash_opt(&mut h, args.base_url.as_deref());
    hash_opt(&mut h, args.version.as_deref());
    hash_opt(&mut h, args.data_dir.as_deref());
    hash_opt(&mut h, args.join_code.as_deref());
    match args.port {
        Some(p) => {
            h.update([1u8]);
            h.update(p.to_be_bytes());
        }
        None => h.update([0u8]),
    }
    h.update([u8::from(args.force_upgrade.unwrap_or(false))]);
    let full = format!("{:x}", h.finalize());
    full[..32].to_owned()
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' refusal type, matching other validators in extra_dispatch
pub(super) fn validate_ssh_host_prepare(
    host: &Host,
    caller: &Caller,
    args: &Value,
) -> Result<(SshHostPrepareArgs, String, ExtraWritePolicy), SurfaceResult> {
    let decoded: SshHostPrepareArgs =
        serde_json::from_value(args.clone()).map_err(|err| invalid_params(err.to_string()))?;
    if decoded.client_request_id.trim().is_empty()
        || decoded.client_request_id.encode_utf16().count() > 256
    {
        return Err(invalid_params(
            "clientRequestId must be 1 to 256 non-blank characters.",
        ));
    }
    let host_alias =
        crate::ssh::host_prepare::validate_ssh_host_alias(&decoded.host).map_err(invalid_params)?;
    authorize_ssh_host_write(host, caller)?;
    let digest = ssh_host_prepare_payload_digest(&host_alias, &decoded);
    let policy = ExtraWritePolicy {
        scope: format!("threads.remote:ssh.host_prepare:{host_alias}:{digest}"),
        allow_session: false,
        summary: "Allow this agent to bootstrap a remote SSH host?".to_owned(),
        detail: format!(
            "The agent wants to run ssh.host_prepare on '{host_alias}' to install or start goat2-host over key-only SSH."
        ),
        handoff_title: format!(
            "This needs a person's threads.remote approval for ssh.host_prepare on '{host_alias}'. GOAT asked them on the needs-you card; call again once they answer."
        ),
    };
    Ok((decoded, host_alias, policy))
}

pub(super) async fn handle_ssh_host_prepare(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let (args, host_alias, policy) = match validate_ssh_host_prepare(host, caller, &args) {
        Ok(v) => v,
        Err(res) => return res,
    };
    if let Err(res) = enforce_extra_write_policy(host, caller, "ssh.host_prepare", policy).await {
        return res;
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let req = crate::ssh::host_prepare::SshHostPrepareRequest {
        host: host_alias,
        archive: args.archive.map(PathBuf::from),
        binary: args.binary.map(PathBuf::from),
        sha256: args.sha256,
        base_url: args.base_url,
        version: args.version,
        data_dir: args.data_dir,
        join_code: args.join_code,
        port: args.port,
        force_upgrade: args.force_upgrade.unwrap_or(false),
    };
    let transport = host.ssh_transport();
    let result = crate::ssh::host_prepare::prepare_host(transport.as_ref(), &req).await;
    match serde_json::to_value(&result) {
        Ok(val) => SurfaceResult::ok(val),
        Err(err) => SurfaceResult::err(
            ErrorCode::Internal,
            "serialize_failed",
            format!("failed to serialize ssh.host_prepare result: {err}"),
            false,
        ),
    }
}

/// The authority `ssh.host_prepare`, `ssh.host_add` and `ssh.host_forget` share: they reach other machines with this
/// machine's SSH keys, so only a top-level owner thread may call them (child and worker threads are refused).
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(crate) fn authorize_ssh_host_write(host: &Host, caller: &Caller) -> Result<(), SurfaceResult> {
    let card = host.store().card(&caller.thread_id);
    let has_parent = card.as_ref().is_some_and(|c| c.parent.is_some());
    let is_user_thread = caller.kind == goat2_contracts::ThreadKind::User
        && card
            .as_ref()
            .is_some_and(|c| c.kind == goat2_contracts::ThreadKind::User);
    let is_child_or_worker = has_parent
        || caller.kind == goat2_contracts::ThreadKind::Worker
        || card
            .as_ref()
            .is_some_and(|c| c.kind == goat2_contracts::ThreadKind::Worker);
    if is_user_thread && !is_child_or_worker {
        Ok(())
    } else {
        Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            format!(
                "unauthorized SSH caller 'mcp:{}': only a top-level owner thread may invoke ssh.host_prepare, ssh.host_add, or ssh.host_forget",
                caller.thread_id
            ),
            false,
        ))
    }
}
