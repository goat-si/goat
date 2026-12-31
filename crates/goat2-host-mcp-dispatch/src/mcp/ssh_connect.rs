//! Agent half of Add a machine over SSH (`ssh.host_add`, `ssh.host_forget` and the SSH targets in
//! `ssh.host_list`): GOAT 1 parity with `goat_ssh_host_add` / `goat_connection_add_ssh` / `goat_ssh_host_forget`
//! (v1 @ 916b5ccc1b2 `packages/contracts/src/agentSurface/entries/ssh.ts:5-64`,
//! `apps/server/src/sshRemote/SshDeviceAdd.ts:60-129`).

use crate::mcp::refusal;
use goat2_contracts::{SshConnectOutcome, SshConnectResult};
use serde_json::Value;

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::mcp::extra_dispatch::{
    SshHostAddArgs, SshHostForgetArgs, authorize_ssh_host_trust, authorize_ssh_host_write,
};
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

/// An agent's call keeps no pending review, even when it is cancelled, so agent calls never crowd out
/// a person's.
struct AgentReview<'a> {
    connector: &'a crate::ssh::connect::SshConnector,
    token: String,
}

impl Drop for AgentReview<'_> {
    fn drop(&mut self) {
        self.connector.withdraw_review(&self.token);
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
    let fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let connector = host.ssh_connector();
    let join = HostFleetJoin { host };
    let connect = async |trust: Option<&str>| {
        connector
            .connect(&join, &args.host, args.user.as_deref(), args.port, trust)
            .await
    };
    let mut result = connect(None).await;
    if result.outcome == SshConnectOutcome::NeedsTrust {
        // The key and its token stay here: the agent never sees them. The service checks that the
        // host still shows the approved key, and a changed key never reaches this point.
        let (Some(key), Some(token)) = (result.host_key.clone(), result.trust_token.clone()) else {
            return refusal::internal("ssh_review_missing", "The SSH host key could not be read.");
        };
        let review = |token| AgentReview {
            connector: &connector,
            token,
        };
        let reviewed = review(token);
        // The approval takes the same lock.
        drop(fenced);
        if let Err(refused) = authorize_ssh_host_trust(host, caller, &args, &key).await {
            return refused;
        }
        let _fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(refused) => return *refused,
        };
        result = connect(Some(&reviewed.token)).await;
        if let Some(token) = result.trust_token.take() {
            drop(review(token));
            return refusal::precondition(
                "host_key_unverified",
                "The host showed another key after the approval, so nothing was pinned. Call again to review it.",
            );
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
            Err(err) => refusal::internal(
                "serialize_failed",
                format!("failed to serialize ssh.host_forget result: {err}"),
            ),
        },
        Ok(Err(message)) => refusal::invalid("ssh_forget_refused", message),
        Err(_) => refusal::internal(
            "ssh_forget_failed",
            "Forgetting the SSH host stopped unexpectedly; check goat_ssh_host_list before retrying.",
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
        refusal::internal(
            "serialize_failed",
            format!("failed to serialize SSH targets: {err}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use goat2_contracts::{RequestOutcome, RuntimeMode, ThreadId, ThreadKind};
    use serde_json::json;

    use crate::api::{ErrorCode, SurfaceResult};
    use crate::mcp::extra_dispatch::handle_host;
    use crate::mcp::extra_dispatch::test_support::{
        make_host, resolve_approval, start_thread_with_mode, start_thread_with_parent_and_mode,
    };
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
        let (thread, caller) =
            start_thread_with_mode(&host, &codex, "ssh-add", &cwd, RuntimeMode::Auto).await;
        let add = async |key: &str| {
            let args = json!({"host": "devbox", "clientRequestId": key});
            let res = handle_host(&host, &caller, "ssh.host_add", args)
                .await
                .expect("ssh.host_add is dispatched");
            let wire = serde_json::to_string(&res).unwrap();
            for hidden in ["SHA256:", "hostKey", "trustToken", "fingerprint\":"] {
                assert!(!wire.contains(hidden), "{hidden} reached the agent: {wire}");
            }
            res
        };
        let SurfaceResult::NeedsHuman { handoff, .. } = add("ssh-add-1").await else {
            panic!("expected needs_human");
        };
        assert!(
            !ssh.calls.lock().unwrap().is_empty(),
            "the host was checked"
        );
        assert_eq!(handoff.kind, "approval");
        assert_eq!(handoff.target_path, "ssh.host_add");
        // The person sees the key on the card.
        let log = serde_json::to_string(&host.store().read_after(&thread, 0).unwrap()).unwrap();
        assert!(log.contains("devbox") && log.contains("SHA256:"), "{log}");
        assert!(
            !home.join(".ssh/goat2-hosts").exists(),
            "nothing is pinned yet"
        );

        resolve_approval(&host, &thread, &handoff.handoff_id, RequestOutcome::Accept).await;
        let SurfaceResult::Ok { value, .. } = add("ssh-add-1").await else {
            panic!("an approved key is pinned by the next call");
        };
        assert_ne!(value["step"], json!("host_key"), "{value}");
        assert!(home.join(".ssh/goat2-hosts").exists());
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

    /// A bot of this machine's owner and the owner's own thread have the same authority. Every
    /// caller below the boundary has none.
    #[tokio::test]
    async fn the_owner_and_an_active_owner_bot_have_the_same_authority() {
        use crate::bot::capabilities::{authorize_local_owner, is_local_owner_conversation};
        use goat2_contracts::bot::{BotRole, BotTrustOrigin};
        use goat2_host_core::bot::registry::{create_bot, update_bot};
        use goat2_host_core::core::commands::{NewThread, create_thread};

        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let full = RuntimeMode::FullAccess;
        let (owner, caller) =
            start_thread_with_mode(&host, &codex, "owner", &cwd, full.clone()).await;
        let engine = host.store().card(&owner).unwrap().engine;
        let face = json!({"shape": "circle", "color": "blue", "goat": false});
        let bot = create_bot(
            &host,
            "Owner bot".into(),
            "test".into(),
            serde_json::from_value(face).unwrap(),
            engine.model_selection.clone(),
            BotRole::Member,
        )
        .unwrap();
        let may = |thread: &ThreadId, kind: ThreadKind| {
            let caller = crate::api::Caller {
                thread_id: thread.clone(),
                kind,
                ..caller.clone()
            };
            let allowed = authorize_local_owner(&host, &caller, "This").is_ok();
            assert!(!allowed || is_local_owner_conversation(&host, thread));
            allowed
        };
        let session = &bot.session_thread_id;
        assert!(may(&owner, ThreadKind::User));
        assert!(may(session, ThreadKind::Bot));
        assert!(!may(session, ThreadKind::User), "a claimed kind must match");
        assert!(!may(&ThreadId::new("missing"), ThreadKind::User));

        let new = |kind, bot_id, launched_by| NewThread {
            project_id: None,
            kind,
            side_chat_of: None,
            title: "thread".into(),
            bot_id,
            parent: None,
            launched_by,
            bot_work_kind: None,
            engine: engine.clone(),
        };
        for channel in [
            "thr_slack_1",
            "thr_discord_unlinked_1",
            "thr_telegram_conv_1",
        ] {
            let thread = new(ThreadKind::Bot, Some(bot.bot_id.clone()), None);
            let id = create_thread(&host, Some(ThreadId::new(channel)), thread)
                .unwrap()
                .id;
            assert!(!may(&id, ThreadKind::Bot), "{channel}");
        }
        let launch = |thread: &ThreadId, machine: Option<&str>| {
            let lineage = json!({
                "kind": "launch", "threadId": thread.as_str(), "environmentId": machine,
                "environmentLabel": machine, "threadTitle": null,
            });
            let lineage = serde_json::from_value(lineage).unwrap();
            let thread = new(ThreadKind::User, None, Some(lineage));
            create_thread(&host, None, thread).unwrap().id
        };
        let side_chat = |of: &ThreadId| {
            let mut thread = new(ThreadKind::User, None, None);
            thread.side_chat_of = Some(of.clone());
            create_thread(&host, None, thread).unwrap().id
        };
        assert!(may(&launch(&owner, None), ThreadKind::User));
        assert!(may(&launch(session, None), ThreadKind::User));
        assert!(!may(
            &launch(&ThreadId::new("thr_slack_1"), None),
            ThreadKind::User
        ));
        // No trusted origin is recorded for this machine.
        assert!(!may(&launch(&owner, Some("peer")), ThreadKind::User));
        for parent in [&owner, session] {
            let (child, _) = start_thread_with_parent_and_mode(
                &host,
                &codex,
                &format!("child-{parent}"),
                &cwd,
                Some(parent.clone()),
                "work",
                full.clone(),
            )
            .await;
            let kind = host.store().card(&child).unwrap().kind;
            assert!(!may(&child, kind), "a child of {parent}");
            assert!(
                !may(&launch(&child, None), ThreadKind::User),
                "launched by a child"
            );
            assert!(
                !may(&side_chat(&child), ThreadKind::User),
                "a child's side chat"
            );
            assert!(
                may(&side_chat(parent), ThreadKind::User),
                "a side chat of {parent}"
            );
        }

        let launched = launch(session, None);
        update_bot(&host, &bot.bot_id, |bot| {
            bot.archived_at = Some("2026-12-31T00:00:00Z".into())
        })
        .unwrap();
        assert!(!may(session, ThreadKind::Bot), "archived");
        assert!(
            !may(&launched, ThreadKind::User),
            "launched by an archived bot"
        );
        update_bot(&host, &bot.bot_id, |bot| {
            bot.archived_at = None;
            bot.trust_origin = BotTrustOrigin::SharedExternal;
        })
        .unwrap();
        assert!(!may(session, ThreadKind::Bot), "not the owner's");
        assert!(
            !may(&launched, ThreadKind::User),
            "launched by another's bot"
        );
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
