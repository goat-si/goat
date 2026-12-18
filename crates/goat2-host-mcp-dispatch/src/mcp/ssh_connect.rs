//! Agent half of Add a machine over SSH (`ssh.host_add`, `ssh.host_forget` and the SSH targets in
//! `ssh.host_list`): GOAT 1 parity with `goat_ssh_host_add` / `goat_connection_add_ssh` / `goat_ssh_host_forget`
//! (v1 @ 916b5ccc1b2 `packages/contracts/src/agentSurface/entries/ssh.ts:5-64`,
//! `apps/server/src/sshRemote/SshDeviceAdd.ts:60-129`).

use goat2_contracts::{SshConnectOutcome, SshConnectResult};
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, Handoff, NextCall, SurfaceResult};
use crate::core::Host;
use crate::mcp::extra_dispatch::{SshHostAddArgs, SshHostForgetArgs, authorize_ssh_host_write};
use crate::ssh_connect::HostFleetJoin;

/// What replaces a host key fingerprint should one ever appear in text an agent receives.
const HIDDEN_FINGERPRINT: &str = "[host key fingerprint hidden]";

use goat2_host_ports::mcp::control_extended::invalid_params;

/// The bounds `ssh_connect` puts on a frame string (1..=max characters, no control character).
fn bounded(value: &str, what: &str, max: usize) -> Result<(), String> {
    let n = value.chars().count();
    if value.trim().is_empty() || n > max || value.chars().any(char::is_control) {
        return Err(format!(
            "{what} must be 1 to {max} characters without control characters."
        ));
    }
    Ok(())
}

fn client_request_id(id: &str) -> Result<(), String> {
    if id.trim().is_empty() || id.encode_utf16().count() > 256 {
        return Err("clientRequestId must be 1 to 256 non-blank characters".to_owned());
    }
    Ok(())
}

/// Replaces every `SHA256:<base64>` run in `text`.
fn hide_fingerprints_in(text: &str) -> String {
    const MARK: &str = "SHA256:";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        out.push_str(&rest[..at]);
        out.push_str(HIDDEN_FINGERPRINT);
        let tail = &rest[at + MARK.len()..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')))
            .unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

fn hide_fingerprints(value: &mut Value) {
    match value {
        Value::String(text) if text.contains("SHA256:") => *text = hide_fingerprints_in(text),
        Value::Array(items) => items.iter_mut().for_each(hide_fingerprints),
        Value::Object(map) => map.values_mut().for_each(hide_fingerprints),
        _ => {}
    }
}

/// An `ssh_connect` result as an agent may see it: never the key under review or its trust token.
pub(crate) fn agent_view(result: SshConnectResult) -> Value {
    let token = result.trust_token.clone();
    let result = SshConnectResult {
        host_key: None,
        trust_token: None,
        ..result
    };
    let mut value = serde_json::to_value(&result).unwrap_or(Value::Null);
    hide_fingerprints(&mut value);
    if let Some(token) = token {
        crate::secrets::redact::redact_value(&mut value, &[token]);
    }
    value
}

/// The terminal command a person runs to review the key themselves.
fn person_command(target: &str, user: Option<&str>, port: Option<u16>) -> String {
    let mut command = format!("goat2 ssh add {target}");
    if let Some(user) = user {
        command.push_str(&format!(" --user {user}"));
    }
    if let Some(port) = port {
        command.push_str(&format!(" --port {port}"));
    }
    command
}

/// `needs_trust` for an agent: a person reviews the key in their own Add a machine (v1
/// `SshDeviceAdd.ts:125-129`); the agent gets neither the fingerprint nor the token.
fn needs_person_review(target: &str, user: Option<&str>, port: Option<u16>) -> SurfaceResult {
    let mut args = json!({ "host": target });
    if let Some(user) = user {
        args["user"] = json!(user);
    }
    if let Some(port) = port {
        args["port"] = json!(port);
    }
    SurfaceResult::NeedsHuman {
        handoff: Handoff {
            handoff_id: format!("ssh_host_trust:{target}"),
            approval: None,
            kind: "host_trust".to_owned(),
            title: format!(
                "{target} offers an SSH host key nobody approved yet, and only a person can check it. Ask them to open Fleet > Add a machine (or run `{}` in a terminal on this machine), compare the fingerprint with the host's own and trust it. Then call goat_ssh_host_add again with a new clientRequestId.",
                person_command(target, user, port)
            ),
            state: "open".to_owned(),
            expires_at: None,
            target_path: "ssh.host_add".to_owned(),
        },
        next: Some(NextCall {
            after: "host_trust".to_owned(),
            path: "ssh.host_add".to_owned(),
            args: Some(args),
        }),
        cell_abort: None,
    }
}

/// `ssh.host_add` / `connection.add_ssh`: check the host, install or start GOAT there and join it to
/// this fleet, as `ssh_connect` without a trust token.
pub(crate) async fn handle_host_add(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: SshHostAddArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(message) = client_request_id(&args.client_request_id)
        .and_then(|()| bounded(&args.host, "host", goat2_contracts::MAX_SSH_TARGET_CHARS))
        .and_then(|()| match args.user.as_deref() {
            Some(user) => bounded(user, "user", goat2_contracts::MAX_SSH_USER_CHARS),
            None => Ok(()),
        })
    {
        return invalid_params(message);
    }
    if args.port == Some(0) {
        return invalid_params("port must be 1 to 65535.");
    }
    if let Err(res) = authorize_ssh_host_write(host, caller) {
        return res;
    }
    if host.is_thread_in_plan_mode(&caller.thread_id) {
        return crate::core::plan_mode_read_only_error("ssh.host_add");
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let connector = host.ssh_connector();
    let mut result = connector
        .connect(
            &HostFleetJoin { host },
            &args.host,
            args.user.as_deref(),
            args.port,
            None,
        )
        .await;
    if result.outcome == SshConnectOutcome::NeedsTrust {
        // Decided after the first check, right before approving: a full-access run the person
        // stands behind (not scheduled, not an unattended wake, not an unverified agent or Pen 2
        // dispatch; crate::grants::full_access_person_run) pins a first-time key itself. The key
        // and trust token never reach the agent, the service re-checks that the host still shows
        // the same key, and a changed key (`HostKeyChanged`) never reaches this point.
        if crate::grants::full_access_person_run(host, caller).await
            && let Some(token) = result.trust_token.clone()
        {
            result = connector
                .connect(
                    &HostFleetJoin { host },
                    &args.host,
                    args.user.as_deref(),
                    args.port,
                    Some(&token),
                )
                .await;
        }
        if result.outcome == SshConnectOutcome::NeedsTrust {
            // The review is the person's: an agent's call keeps no pending review, so agent calls never crowd out one.
            if let Some(token) = result.trust_token.as_deref() {
                connector.withdraw_review(token);
            }
            return needs_person_review(&args.host, args.user.as_deref(), args.port);
        }
    }
    SurfaceResult::ok(agent_view(result))
}

/// `ssh.host_forget`: remove the alias and pinned key GOAT made for an address (`ssh_forget`).
pub(crate) async fn handle_host_forget(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: SshHostForgetArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(message) = client_request_id(&args.client_request_id)
        .and_then(|()| bounded(&args.alias, "alias", goat2_contracts::MAX_SSH_TARGET_CHARS))
    {
        return invalid_params(message);
    }
    if let Err(res) = authorize_ssh_host_write(host, caller) {
        return res;
    }
    if host.is_thread_in_plan_mode(&caller.thread_id) {
        return crate::core::plan_mode_read_only_error("ssh.host_forget");
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let connector = host.ssh_connector();
    let alias = args.alias;
    match tokio::task::spawn_blocking(move || connector.forget(&alias)).await {
        Ok(Ok(forgotten)) => match serde_json::to_value(forgotten) {
            Ok(value) => SurfaceResult::ok(value),
            Err(err) => SurfaceResult::err(
                ErrorCode::Internal,
                "serialize_failed",
                format!("failed to serialize ssh.host_forget result: {err}"),
                false,
            ),
        },
        Ok(Err(message)) => SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "ssh_forget_refused",
            message,
            false,
        ),
        Err(_) => SurfaceResult::err(
            ErrorCode::Internal,
            "ssh_forget_failed",
            "Forgetting the SSH host stopped unexpectedly; check goat_ssh_host_list before retrying.",
            false,
        ),
    }
}

/// The SSH targets `ssh.host_add` takes, names and sources only (`ssh_hosts_list`), read again on each call.
pub(crate) async fn ssh_targets(host: &Host) -> Result<Value, SurfaceResult> {
    let connector = host.ssh_connector();
    let list = tokio::task::spawn_blocking(move || connector.list())
        .await
        .map_err(|_| {
            SurfaceResult::err(
                ErrorCode::Internal,
                "ssh_hosts_failed",
                "Reading this machine's SSH hosts stopped unexpectedly.",
                true,
            )
        })?;
    serde_json::to_value(list.hosts).map_err(|err| {
        SurfaceResult::err(
            ErrorCode::Internal,
            "serialize_failed",
            format!("failed to serialize SSH targets: {err}"),
            false,
        )
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use goat2_contracts::{RuntimeMode, ThreadKind};
    use serde_json::json;

    use crate::api::{ErrorCode, SurfaceResult};
    use crate::mcp::extra_dispatch::handle_host;
    use crate::mcp::extra_dispatch::test_support::{make_host, start_thread_with_mode};
    use crate::ssh::connect::SshConnector;
    use crate::ssh::host_key::SshRunner;
    use crate::ssh::host_prepare::{SshExecOutput, SshTransportError};

    const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

    /// OpenSSH for one host devbox (10.0.0.5:2222) whose key nobody trusts yet (as in goat2-host's
    /// tests/ssh_connect_ws.rs, including what OpenSSH resolves for GOAT's alias once pinned).
    struct ScriptedSsh {
        home: PathBuf,
        calls: Mutex<Vec<Vec<String>>>,
    }

    #[async_trait]
    impl SshRunner for ScriptedSsh {
        async fn ssh(
            &self,
            args: Vec<String>,
            _t: Duration,
        ) -> Result<SshExecOutput, SshTransportError> {
            self.calls.lock().unwrap().push(args.clone());
            let reply = |code: i32, stdout: &str, stderr: &str| SshExecOutput {
                exit_code: code,
                stdout: stdout.into(),
                stderr: stderr.into(),
            };
            if args.first().map(String::as_str) == Some("-G") {
                let dest = args.last().cloned().unwrap_or_default();
                if dest.starts_with("goat2-") {
                    let pin = self
                        .home
                        .join(format!(".ssh/goat2-hosts/{dest}.known_hosts"));
                    return Ok(reply(
                        0,
                        &format!(
                            "hostname 10.0.0.5\nport 2222\nuser jun\nhostkeyalias {dest}\nuserknownhostsfile {}\nglobalknownhostsfile {}\nstricthostkeychecking true\nupdatehostkeys false\n",
                            pin.display(),
                            crate::ssh::host_key::NULL_FILE
                        ),
                        "",
                    ));
                }
                return Ok(reply(
                    0,
                    "hostname 10.0.0.5\nport 2222\nuser jun\nhostkeyalias none\n",
                    "",
                ));
            }
            if let Some(path) = args
                .iter()
                .find_map(|a| a.strip_prefix("UserKnownHostsFile="))
            {
                std::fs::write(
                    path.trim_matches('"'),
                    format!("[10.0.0.5]:2222 ssh-ed25519 {KEY}\n"),
                )
                .unwrap();
                return Ok(reply(255, "", "Permission denied (none)."));
            }
            Ok(reply(
                255,
                "",
                "No ED25519 host key is known for [10.0.0.5]:2222 and you have requested strict checking.\nHost key verification failed.\n",
            ))
        }
    }

    fn ssh_home() -> (tempfile::TempDir, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().to_path_buf();
        std::fs::create_dir_all(path.join(".ssh")).unwrap();
        std::fs::write(
            path.join(".ssh/config"),
            "Host devbox\n  HostName 10.0.0.5\n  Port 2222\n",
        )
        .unwrap();
        (home, path)
    }

    fn connector(home: &Path, data: &Path) -> (Arc<ScriptedSsh>, Arc<SshConnector>) {
        let ssh = Arc::new(ScriptedSsh {
            home: home.to_path_buf(),
            calls: Mutex::default(),
        });
        let connector = Arc::new(SshConnector::new(
            ssh.clone(),
            home.to_path_buf(),
            data.join("ssh-scratch"),
        ));
        (ssh, connector)
    }

    #[test]
    fn agent_text_never_carries_a_fingerprint() {
        assert_eq!(
            super::hide_fingerprints_in(
                "key SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU changed"
            ),
            "key [host key fingerprint hidden] changed"
        );
    }

    #[tokio::test]
    async fn ssh_host_add_needs_trust_hides_the_key_and_token_from_the_agent() {
        let (host, codex, dir) = make_host().await;
        let (_home, home) = ssh_home();
        let (ssh, connector) = connector(&home, dir.path());
        host.set_ssh_connector(connector);
        let cwd = dir.path().display().to_string();
        // Outside full-access, a first-time key goes to the person's review.
        let (_, caller) =
            start_thread_with_mode(&host, &codex, "ssh-add", &cwd, RuntimeMode::Auto).await;

        let res = handle_host(
            &host,
            &caller,
            "ssh.host_add",
            json!({"host": "devbox", "clientRequestId": "ssh-add-1"}),
        )
        .await
        .expect("ssh.host_add is dispatched");
        assert!(
            !ssh.calls.lock().unwrap().is_empty(),
            "the host was checked"
        );
        let wire = serde_json::to_string(&res).unwrap();
        for hidden in ["SHA256:", "hostKey", "trustToken", "fingerprint\":"] {
            assert!(!wire.contains(hidden), "{hidden} reached the agent: {wire}");
        }
        let SurfaceResult::NeedsHuman { handoff, next, .. } = res else {
            panic!("expected needs_human: {wire}");
        };
        assert_eq!(handoff.kind, "host_trust");
        assert_eq!(handoff.target_path, "ssh.host_add");
        assert!(
            handoff.title.contains("Fleet > Add a machine"),
            "{}",
            handoff.title
        );
        assert!(
            handoff.title.contains("goat2 ssh add devbox"),
            "{}",
            handoff.title
        );
        assert!(
            handoff.title.contains("goat_ssh_host_add"),
            "{}",
            handoff.title
        );
        let next = next.expect("next call");
        assert_eq!(next.path, "ssh.host_add");
        assert_eq!(next.args, Some(json!({"host": "devbox"})));
    }

    #[tokio::test]
    async fn ssh_host_add_in_full_access_pins_a_first_time_key_without_a_review() {
        let (host, codex, dir) = make_host().await;
        let (_home, home) = ssh_home();
        let (ssh, connector) = connector(&home, dir.path());
        host.set_ssh_connector(connector);
        let cwd = dir.path().display().to_string();
        let (_, caller) =
            start_thread_with_mode(&host, &codex, "ssh-add-full", &cwd, RuntimeMode::FullAccess)
                .await;

        let res = handle_host(
            &host,
            &caller,
            "ssh.host_add",
            json!({"host": "devbox", "clientRequestId": "ssh-add-full"}),
        )
        .await
        .expect("ssh.host_add is dispatched");
        let wire = serde_json::to_string(&res).unwrap();
        for hidden in ["SHA256:", "hostKey", "trustToken", "fingerprint\":"] {
            assert!(!wire.contains(hidden), "{hidden} reached the agent: {wire}");
        }
        let SurfaceResult::Ok { value, .. } = res else {
            panic!("full-access ssh.host_add must not ask for a review: {wire}");
        };
        // The key is pinned durably; the call then stops at the fleet step, which needs this
        // machine's Pen (a test host has none), never at the host key.
        assert_eq!(value["outcome"], json!("failed"), "{wire}");
        assert_ne!(value["failure"], json!("host_key_unverified"), "{wire}");
        assert_ne!(value["step"], json!("host_key"), "{wire}");
        let pins: Vec<_> = std::fs::read_dir(home.join(".ssh/goat2-hosts"))
            .expect("GOAT's pin folder exists")
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("goat2-10-0-0-5-") && name.ends_with(".known_hosts"))
            .collect();
        assert_eq!(pins.len(), 1, "exactly one durable pin: {pins:?}");
        assert!(!ssh.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn ssh_host_add_never_takes_a_trust_token_from_an_agent() {
        let (host, codex, dir) = make_host().await;
        let (_home, home) = ssh_home();
        let (ssh, connector) = connector(&home, dir.path());
        host.set_ssh_connector(connector);
        let cwd = dir.path().display().to_string();
        let (_, caller) =
            start_thread_with_mode(&host, &codex, "ssh-add-tok", &cwd, RuntimeMode::FullAccess)
                .await;
        let res = handle_host(
            &host,
            &caller,
            "ssh.host_add",
            json!({
                "host": "devbox",
                "trustToken": "0123456789abcdef0123456789abcdef",
                "clientRequestId": "ssh-add-tok"
            }),
        )
        .await
        .expect("ssh.host_add is dispatched");
        assert!(
            matches!(&res, SurfaceResult::Error { error } if error.code == ErrorCode::InvalidRequest),
            "{res:?}"
        );
        assert!(ssh.calls.lock().unwrap().is_empty(), "nothing ran");
    }

    #[tokio::test]
    async fn ssh_host_add_and_forget_refuse_child_and_worker_threads() {
        let (host, codex, dir) = make_host().await;
        let (_home, home) = ssh_home();
        let (ssh, connector) = connector(&home, dir.path());
        host.set_ssh_connector(connector);
        let cwd = dir.path().display().to_string();
        let (_, owner) =
            start_thread_with_mode(&host, &codex, "ssh-owner", &cwd, RuntimeMode::FullAccess).await;
        let mut worker = owner.clone();
        worker.kind = ThreadKind::Worker;
        for (path, args) in [
            (
                "ssh.host_add",
                json!({"host": "devbox", "clientRequestId": "w-add"}),
            ),
            (
                "ssh.host_forget",
                json!({"alias": "goat2-devbox", "clientRequestId": "w-forget"}),
            ),
        ] {
            let res = handle_host(&host, &worker, path, args)
                .await
                .unwrap_or_else(|| panic!("{path} is dispatched"));
            assert!(
                matches!(&res, SurfaceResult::Error { error } if error.code == ErrorCode::PermissionDenied),
                "{path}: {res:?}"
            );
        }
        assert!(ssh.calls.lock().unwrap().is_empty(), "nothing ran");
    }

    #[tokio::test]
    async fn ssh_host_add_failure_reports_message_without_review_fields() {
        let (host, codex, dir) = make_host().await;
        let (_home, home) = ssh_home();
        let (_ssh, connector) = connector(&home, dir.path());
        host.set_ssh_connector(connector);
        let cwd = dir.path().display().to_string();
        let (_, caller) =
            start_thread_with_mode(&host, &codex, "ssh-add-bad", &cwd, RuntimeMode::FullAccess)
                .await;
        let res = handle_host(
            &host,
            &caller,
            "ssh.host_add",
            json!({"host": "-oProxyCommand=sh", "clientRequestId": "ssh-add-bad"}),
        )
        .await
        .expect("ssh.host_add is dispatched");
        let SurfaceResult::Ok { value, .. } = res else {
            panic!("expected an ok result with outcome failed: {res:?}");
        };
        assert_eq!(value["outcome"], json!("failed"));
        assert_eq!(value["failure"], json!("invalid_target"));
        assert!(value["message"].as_str().is_some_and(|m| !m.is_empty()));
        assert!(value.get("hostKey").is_none() && value.get("trustToken").is_none());
    }

    #[tokio::test]
    async fn ssh_host_forget_and_host_list_targets() {
        let (host, codex, dir) = make_host().await;
        let (_home, home) = ssh_home();
        let (_ssh, connector) = connector(&home, dir.path());
        host.set_ssh_connector(connector);
        let cwd = dir.path().display().to_string();
        let (_, caller) =
            start_thread_with_mode(&host, &codex, "ssh-forget", &cwd, RuntimeMode::FullAccess)
                .await;

        let list = handle_host(&host, &caller, "ssh.host_list", json!({}))
            .await
            .unwrap();
        let SurfaceResult::Ok { value, .. } = list else {
            panic!("expected ok ssh.host_list: {list:?}");
        };
        assert_eq!(
            value["sshTargets"],
            json!([{"target": "devbox", "source": "ssh_config"}])
        );

        let forgot = handle_host(
            &host,
            &caller,
            "ssh.host_forget",
            json!({"alias": "goat2-10-0-0-5-2222", "clientRequestId": "forget-1"}),
        )
        .await
        .expect("ssh.host_forget is dispatched");
        let SurfaceResult::Ok { value, .. } = forgot else {
            panic!("expected ok ssh.host_forget: {forgot:?}");
        };
        assert_eq!(
            value,
            json!({"alias": "goat2-10-0-0-5-2222", "removed": false})
        );
    }
}
