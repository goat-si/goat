//! `goat2 ssh` subcommand handlers (`list`, `status`, `hosts`, `add`, `forget`). `add` is the person at their
//! terminal: it shows a host key nobody approved yet and asks before trusting it. With `--json` or no terminal it
//! says a person must review the key and returns neither the fingerprint nor the review token.

use std::collections::HashSet;
use std::path::Path;

use std::time::Duration;

use goat2_contracts::{
    ClientFrame, FleetMachine, MachineState, SshConnectOutcome, SshConnectResult,
};
use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::SshCommand;
use crate::cli::client::{COMMAND_TIMEOUT, HostClient, scrub_text};

/// How long one `ssh_connect` may take: the host checks the key, installs or starts GOAT and waits for the join.
const SSH_CONNECT_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// Executes a `goat2 ssh` subcommand.
pub async fn execute(data_dir: &Path, command: &SshCommand) -> CliOutcome {
    match command {
        SshCommand::List => execute_list(data_dir).await,
        SshCommand::Status { host } => execute_status(data_dir, host.as_deref()).await,
        SshCommand::Hosts => execute_hosts(data_dir).await,
        SshCommand::Add { .. } => execute_add(data_dir, command, None).await,
        SshCommand::Forget { alias } => execute_forget(data_dir, alias).await,
    }
}

fn is_reachable(machine: &FleetMachine) -> bool {
    machine.status.state == MachineState::Online
}

fn summarize_host(machine: &FleetMachine) -> Value {
    json!({
        "host": machine.status.machine.node_id,
        "name": machine.status.machine.name,
        "state": machine.status.state,
        "reachable": is_reachable(machine),
        "machine": machine,
    })
}

async fn execute_list(data_dir: &Path) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_fleet().await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    let snapshot = match res {
        Ok(s) => s,
        Err(err) => return err,
    };

    let hosts: Vec<Value> = snapshot.machines.iter().map(summarize_host).collect();
    let mut payload = json!({
        "hosts": hosts,
        "alerts": snapshot.alerts,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_status(data_dir: &Path, target: Option<&str>) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_fleet().await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    let snapshot = match res {
        Ok(s) => s,
        Err(err) => return err,
    };

    let (matched_machines, matched_alerts) = if let Some(target) = target {
        let matched: Vec<FleetMachine> = snapshot
            .machines
            .into_iter()
            .filter(|m| {
                m.status.machine.node_id == target
                    || m.status.machine.name.eq_ignore_ascii_case(target)
            })
            .collect();
        if matched.is_empty() {
            return CliOutcome::error(
                "host_not_found",
                scrub_text(&format!("host not found: {target}"), &secrets),
            );
        }
        let matched_ids: HashSet<String> = matched
            .iter()
            .map(|m| m.status.machine.node_id.clone())
            .collect();
        let alerts: Vec<_> = snapshot
            .alerts
            .into_iter()
            .filter(|a| {
                matched_ids.contains(&a.machine.node_id)
                    || a.holder
                        .as_ref()
                        .is_some_and(|h| matched_ids.contains(&h.node_id))
                    || a.machine.node_id == target
            })
            .collect();
        (matched, alerts)
    } else {
        (snapshot.machines, snapshot.alerts)
    };

    let total = matched_machines.len();
    let reachable = matched_machines.iter().filter(|m| is_reachable(m)).count();
    let hosts: Vec<Value> = matched_machines.iter().map(summarize_host).collect();

    let mut payload = json!({
        "hosts": hosts,
        "total": total,
        "reachable": reachable,
        "alerts": matched_alerts,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

/// What `goat2 ssh add` asks the host to connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddRequest {
    pub target: String,
    pub user: Option<String>,
    pub port: Option<u16>,
}

/// The person at the terminal deciding on a host key.
pub trait TrustPrompt {
    /// Shows `review` and asks; true only on an explicit yes.
    fn confirm(&mut self, review: &str) -> bool;
}

/// The person at this terminal: the review and the question go to stderr, the answer comes from stdin.
pub struct TerminalPrompt;

impl TrustPrompt for TerminalPrompt {
    fn confirm(&mut self, review: &str) -> bool {
        use std::io::Write as _;
        {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "{review}\nTrust this key and connect? [y/N] ");
            let _ = err.flush();
        }
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).is_ok() && is_yes(&line)
    }
}

/// One `ssh_connect` on the host, each with a fresh clientRequestId.
pub trait ConnectCall {
    fn connect(
        &mut self,
        request: &AddRequest,
        trust: Option<&str>,
    ) -> impl std::future::Future<Output = Result<SshConnectResult, CliOutcome>> + Send;
}

/// The live host at `data_dir`: one connection per call, so a person can take their time between the two.
struct HostCalls<'a> {
    data_dir: &'a Path,
}

impl ConnectCall for HostCalls<'_> {
    fn connect(
        &mut self,
        request: &AddRequest,
        trust: Option<&str>,
    ) -> impl std::future::Future<Output = Result<SshConnectResult, CliOutcome>> + Send {
        let data_dir = self.data_dir.to_path_buf();
        let request = request.clone();
        let trust = trust.map(str::to_owned);
        async move {
            let mut client = HostClient::connect(&data_dir).await?;
            let req_id = client.next_id("ssh-connect");
            let frame = ClientFrame::SshConnect {
                req_id: req_id.clone(),
                client_request_id: client.next_id("req"),
                target: request.target,
                user: request.user,
                port: request.port,
                trust_token: trust,
            };
            let res = client
                .send_command(&req_id, &frame, SSH_CONNECT_TIMEOUT)
                .await;
            let secrets = client.secrets().to_vec();
            client.close().await;
            let mut result = res?
                .and_then(|v| v.ssh_connect)
                .map(|b| *b)
                .ok_or_else(|| {
                    CliOutcome::error(
                        "protocol_error",
                        "goat2-host returned an empty ssh_connect response",
                    )
                })?;
            for text in [&mut result.message, &mut result.fix].into_iter().flatten() {
                *text = scrub_text(text, &secrets);
            }
            Ok(result)
        }
    }
}

/// `goat2 ssh add` against the live host; `prompt` is the person at a terminal, when there is one.
pub async fn execute_add(
    data_dir: &Path,
    command: &SshCommand,
    prompt: Option<&mut dyn TrustPrompt>,
) -> CliOutcome {
    let SshCommand::Add {
        target,
        user,
        port,
        trust,
    } = command
    else {
        return CliOutcome::error("unsupported_dispatch", "not a goat2 ssh add command");
    };
    let request = AddRequest {
        target: target.clone(),
        user: user.clone(),
        port: *port,
    };
    run_add(
        &mut HostCalls { data_dir },
        &request,
        trust.as_deref(),
        prompt,
    )
    .await
}

/// `goat2 ssh add`: connect, and on needs_trust ask the person (when there is one) and connect again with the token.
pub(crate) async fn run_add<C: ConnectCall>(
    calls: &mut C,
    request: &AddRequest,
    trust: Option<&str>,
    prompt: Option<&mut dyn TrustPrompt>,
) -> CliOutcome {
    let first = match calls.connect(request, trust).await {
        Ok(result) => result,
        Err(err) => return err,
    };
    let (Some(prompt), Some(token), None) = (prompt, first.trust_token.clone(), trust) else {
        return add_outcome(first, request);
    };
    if first.outcome != SshConnectOutcome::NeedsTrust {
        return add_outcome(first, request);
    }
    if !prompt.confirm(&review_text(&first)) {
        return CliOutcome::error(
            "host_key_not_trusted",
            format!(
                "You did not trust the host key of {}; nothing was changed.",
                request.target
            ),
        );
    }
    match calls.connect(request, Some(&token)).await {
        Ok(result) => add_outcome(result, request),
        Err(err) => err,
    }
}

fn result_value(result: &SshConnectResult) -> Value {
    serde_json::to_value(result).unwrap_or(Value::Null)
}

/// The CLI outcome of one `ssh_connect` result with nobody to ask.
pub(crate) fn add_outcome(result: SshConnectResult, request: &AddRequest) -> CliOutcome {
    match result.outcome {
        SshConnectOutcome::Connected => CliOutcome::Applied(result_value(&result)),
        SshConnectOutcome::NeedsTrust => {
            // Nobody at a terminal to ask: the key and its review token stay with the person. A script or an agent
            // gets neither (GOAT 1: fingerprints are for the person only, SshDeviceAdd.ts:125-129).
            let mut rerun = format!("goat2 ssh add {}", request.target);
            if let Some(user) = &request.user {
                rerun.push_str(&format!(" --user {user}"));
            }
            if let Some(port) = request.port {
                rerun.push_str(&format!(" --port {port}"));
            }
            let message = format!(
                "{} presented a host key nobody approved yet. A person must review it: run {rerun} in a terminal, or open Fleet > Add a machine.",
                request.target
            );
            let mut shown = result;
            shown.host_key = None;
            shown.trust_token = None;
            CliOutcome::NeedsApproval {
                handoff_id: None,
                message,
                details: Some(result_value(&shown)),
            }
        }
        SshConnectOutcome::Failed => {
            let code = result
                .failure
                .and_then(|f| serde_json::to_value(f).ok())
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "ssh_connect_failed".to_owned());
            let step = serde_json::to_value(result.step)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            let mut message = format!(
                "Could not connect {} (step {step}): {}",
                result.target,
                result
                    .message
                    .as_deref()
                    .unwrap_or("the host did not connect.")
            );
            if let Some(fix) = &result.fix {
                message.push_str(&format!("\nFix: {fix}"));
            }
            CliOutcome::error(code, message)
        }
    }
}

/// What the person reads before deciding on a key (never the token).
pub(crate) fn review_text(result: &SshConnectResult) -> String {
    let mut text = format!(
        "{} offers an SSH host key nobody approved yet.",
        result.target
    );
    if let Some(key) = &result.host_key {
        text.push_str(&format!(
            "\n  Fingerprint: {}\n  Algorithm:   {}",
            key.fingerprint, key.algorithm
        ));
    }
    text.push_str(
        "\nCompare it with the host's own key (on the host: ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub, or the file for this algorithm).",
    );
    text
}

/// Whether the person's answer is yes.
pub(crate) fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

async fn execute_hosts(data_dir: &Path) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };
    let req_id = client.next_id("ssh-hosts");
    let frame = ClientFrame::SshHostsList {
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
    };
    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;
    match res.map(|v| v.and_then(|v| v.ssh_hosts)) {
        Ok(Some(list)) => CliOutcome::Applied(json!({ "hosts": list.hosts })),
        Ok(None) => CliOutcome::error(
            "protocol_error",
            "goat2-host returned an empty ssh_hosts_list response",
        ),
        Err(err) => err,
    }
}

async fn execute_forget(data_dir: &Path, alias: &str) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };
    let req_id = client.next_id("ssh-forget");
    let frame = ClientFrame::SshForget {
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        alias: alias.to_owned(),
    };
    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;
    match res.map(|v| v.and_then(|v| v.ssh_forget)) {
        Ok(Some(forgotten)) => {
            CliOutcome::Applied(serde_json::to_value(*forgotten).unwrap_or(Value::Null))
        }
        Ok(None) => CliOutcome::error(
            "protocol_error",
            "goat2-host returned an empty ssh_forget response",
        ),
        Err(err) => err,
    }
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{
        MachineRef, SshConnectFailure, SshConnectOutcome, SshConnectResult, SshConnectStep,
        SshHostKey,
    };
    use serde_json::{Value, json};

    use super::*;
    use crate::cli::args::{CliCommand, SshCommand, parse};
    use crate::cli::output::format_outcome;
    use crate::cli::{EXIT_ERROR, EXIT_NEEDS_APPROVAL, EXIT_OK};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";
    const FP: &str = "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU";

    fn ssh(args: &[&str]) -> Result<SshCommand, String> {
        let argv: Vec<&str> = std::iter::once("ssh").chain(args.iter().copied()).collect();
        match parse(argv) {
            Ok(parsed) => match parsed.command {
                CliCommand::Ssh(cmd) => Ok(cmd),
                other => panic!("not an ssh command: {other:?}"),
            },
            Err(err) => Err(err.code.to_string()),
        }
    }

    fn add(target: &str, user: Option<&str>, port: Option<u16>, trust: Option<&str>) -> SshCommand {
        SshCommand::Add {
            target: target.into(),
            user: user.map(Into::into),
            port,
            trust: trust.map(Into::into),
        }
    }

    fn base(outcome: SshConnectOutcome, step: SshConnectStep) -> SshConnectResult {
        SshConnectResult {
            target: "10.0.0.5".into(),
            alias: None,
            outcome,
            step,
            host_key: None,
            trust_token: None,
            failure: None,
            message: None,
            fix: None,
            machine: None,
            prepare: None,
        }
    }

    fn needs_trust() -> SshConnectResult {
        SshConnectResult {
            alias: Some("goat2-10-0-0-5-2222".into()),
            host_key: Some(SshHostKey {
                fingerprint: FP.into(),
                algorithm: "ssh-ed25519".into(),
            }),
            trust_token: Some(TOKEN.into()),
            ..base(SshConnectOutcome::NeedsTrust, SshConnectStep::HostKey)
        }
    }

    fn connected() -> SshConnectResult {
        SshConnectResult {
            alias: Some("goat2-10-0-0-5-2222".into()),
            machine: Some(MachineRef {
                node_id: "node-b".into(),
                name: "Build Box".into(),
            }),
            ..base(SshConnectOutcome::Connected, SshConnectStep::Done)
        }
    }

    fn request() -> AddRequest {
        AddRequest {
            target: "10.0.0.5".into(),
            user: Some("jun".into()),
            port: Some(2222),
        }
    }

    #[test]
    fn parses_ssh_hosts_add_and_forget() {
        assert_eq!(ssh(&["hosts"]), Ok(SshCommand::Hosts));
        assert_eq!(ssh(&["add", "devbox"]), Ok(add("devbox", None, None, None)));
        assert_eq!(
            ssh(&["add", "jun@10.0.0.5:2222"]),
            Ok(add("jun@10.0.0.5:2222", None, None, None))
        );
        assert_eq!(
            ssh(&["add", "10.0.0.5", "--user", "jun", "--port", "2222"]),
            Ok(add("10.0.0.5", Some("jun"), Some(2222), None))
        );
        assert_eq!(
            ssh(&[
                "add",
                "--port=2222",
                "10.0.0.5",
                "--user=jun",
                "--trust",
                TOKEN
            ]),
            Ok(add("10.0.0.5", Some("jun"), Some(2222), Some(TOKEN)))
        );
        assert_eq!(
            ssh(&["forget", "goat2-10-0-0-5-2222"]),
            Ok(SshCommand::Forget {
                alias: "goat2-10-0-0-5-2222".into()
            })
        );
    }

    #[test]
    fn rejects_bad_ssh_add_and_forget_arguments() {
        for bad in [
            &["hosts", "extra"][..],
            &["add"],
            &["add", "a", "b"],
            &["add", "a", "--port", "0"],
            &["add", "a", "--port", "70000"],
            &["add", "a", "--port", "x"],
            &["add", "a", "--port"],
            &["add", "a", "--user", ""],
            &["add", "a", "--trust", "short"],
            &["add", "a", "--trust", "has spaces in it 0123456789"],
            &["add", "a", "--user", "u", "--user", "v"],
            &["add", "a", "--yes"],
            &["forget"],
            &["forget", "a", "b"],
            &["forget", "--all"],
        ] {
            assert_eq!(ssh(bad), Err("invalid_arguments".into()), "{bad:?}");
        }
        let long = "h".repeat(257);
        assert_eq!(ssh(&["add", &long]), Err("invalid_arguments".into()));
    }

    #[test]
    fn needs_trust_with_nobody_to_ask_keeps_the_key_and_token_from_the_caller() {
        let outcome = add_outcome(needs_trust(), &request());
        let cmd = CliCommand::Ssh(add("10.0.0.5", Some("jun"), Some(2222), None));
        let human = format_outcome(&outcome, Some(&cmd), false);
        assert_eq!(human.exit_code, EXIT_NEEDS_APPROVAL);
        assert!(
            human
                .stdout
                .contains("goat2 ssh add 10.0.0.5 --user jun --port 2222 in a terminal"),
            "{}",
            human.stdout
        );
        assert!(human.stdout.contains("Fleet > Add a machine"));
        let out = format_outcome(&outcome, Some(&cmd), true);
        assert_eq!(out.exit_code, EXIT_NEEDS_APPROVAL);
        for text in [&human.stdout, &out.stdout] {
            assert!(!text.contains(TOKEN), "token leaked: {text}");
            assert!(!text.contains("SHA256:"), "fingerprint leaked: {text}");
        }
        let value: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(value["status"], json!("needs_approval"));
        assert!(value["details"].get("trustToken").is_none());
        assert!(value["details"].get("hostKey").is_none());
    }

    #[test]
    fn the_person_reads_the_key_and_only_yes_trusts_it() {
        let text = review_text(&needs_trust());
        assert!(text.contains(FP) && text.contains("ssh-ed25519"), "{text}");
        assert!(text.contains("10.0.0.5"), "{text}");
        assert!(
            !text.contains(TOKEN),
            "the token is no business of the person: {text}"
        );
        for yes in ["y", "Y", "yes\n", " YES "] {
            assert!(is_yes(yes), "{yes:?}");
        }
        for no in ["", "\n", "n", "no", "yess", "sure"] {
            assert!(!is_yes(no), "{no:?}");
        }
    }

    #[test]
    fn connected_and_failed_render_for_the_person() {
        let cmd = CliCommand::Ssh(add("10.0.0.5", None, None, None));
        let out = format_outcome(&add_outcome(connected(), &request()), Some(&cmd), false);
        assert_eq!(out.exit_code, EXIT_OK);
        assert!(
            out.stdout.contains(
                "Connected 10.0.0.5 (goat2-10-0-0-5-2222): Build Box (node-b) joined this fleet."
            ),
            "{}",
            out.stdout
        );

        let failed = SshConnectResult {
            failure: Some(SshConnectFailure::AuthFailed),
            message: Some("The host refused this computer's SSH key.".into()),
            fix: Some("ssh-copy-id -p 2222 jun@10.0.0.5".into()),
            ..base(SshConnectOutcome::Failed, SshConnectStep::SignIn)
        };
        let out = format_outcome(&add_outcome(failed.clone(), &request()), Some(&cmd), false);
        assert_eq!(out.exit_code, EXIT_ERROR);
        assert!(out.stderr.contains("error[auth_failed]"), "{}", out.stderr);
        assert!(
            out.stderr
                .contains("The host refused this computer's SSH key."),
            "{}",
            out.stderr
        );
        assert!(
            out.stderr.contains("Fix: ssh-copy-id -p 2222 jun@10.0.0.5"),
            "{}",
            out.stderr
        );
        let json_out = format_outcome(&add_outcome(failed, &request()), Some(&cmd), true);
        let value: Value = serde_json::from_str(&json_out.stdout).unwrap();
        assert_eq!(value["code"], json!("auth_failed"));
    }

    #[test]
    fn ssh_hosts_and_forget_render() {
        let cmd = CliCommand::Ssh(SshCommand::Hosts);
        let listed = CliOutcome::Applied(json!({"hosts": [
            {"target": "devbox", "source": "ssh_config"},
            {"target": "goat2-pen-mini", "source": "pen"},
        ]}));
        let out = format_outcome(&listed, Some(&cmd), false);
        assert_eq!(
            out.stdout,
            "TARGET\tSOURCE\ndevbox\tssh_config\ngoat2-pen-mini\tpen"
        );
        let empty = format_outcome(
            &CliOutcome::Applied(json!({"hosts": []})),
            Some(&cmd),
            false,
        );
        assert!(
            empty.stdout.starts_with("No SSH hosts found"),
            "{}",
            empty.stdout
        );

        let cmd = CliCommand::Ssh(SshCommand::Forget {
            alias: "goat2-x".into(),
        });
        let gone = format_outcome(
            &CliOutcome::Applied(json!({"alias": "goat2-x", "removed": true})),
            Some(&cmd),
            false,
        );
        assert_eq!(
            gone.stdout,
            "Forgot goat2-x: removed its alias and pinned host key."
        );
        let none = format_outcome(
            &CliOutcome::Applied(json!({"alias": "goat2-x", "removed": false})),
            Some(&cmd),
            false,
        );
        assert_eq!(none.stdout, "GOAT had nothing to forget for goat2-x.");
    }

    /// The host side of a scripted `goat2 ssh add`: answers in order and records each trust argument.
    struct Scripted {
        answers: Vec<SshConnectResult>,
        trusts: Vec<Option<String>>,
    }

    impl ConnectCall for Scripted {
        fn connect(
            &mut self,
            _request: &AddRequest,
            trust: Option<&str>,
        ) -> impl std::future::Future<Output = Result<SshConnectResult, CliOutcome>> + Send
        {
            self.trusts.push(trust.map(str::to_owned));
            let answer = self.answers.remove(0);
            async move { Ok(answer) }
        }
    }

    struct Answer {
        yes: bool,
        shown: Vec<String>,
    }

    impl TrustPrompt for Answer {
        fn confirm(&mut self, review: &str) -> bool {
            self.shown.push(review.to_owned());
            self.yes
        }
    }

    #[tokio::test]
    async fn a_person_at_a_terminal_approves_and_the_add_connects_with_the_token() {
        let mut host = Scripted {
            answers: vec![needs_trust(), connected()],
            trusts: Vec::new(),
        };
        let mut person = Answer {
            yes: true,
            shown: Vec::new(),
        };
        let outcome = run_add(&mut host, &request(), None, Some(&mut person)).await;
        assert!(
            matches!(outcome, CliOutcome::Applied(ref v) if v["outcome"] == "connected"),
            "{outcome:?}"
        );
        assert_eq!(host.trusts, vec![None, Some(TOKEN.to_owned())]);
        assert_eq!(person.shown.len(), 1);
        assert!(person.shown[0].contains(FP));
    }

    #[tokio::test]
    async fn a_person_who_declines_changes_nothing() {
        let mut host = Scripted {
            answers: vec![needs_trust()],
            trusts: Vec::new(),
        };
        let mut person = Answer {
            yes: false,
            shown: Vec::new(),
        };
        let outcome = run_add(&mut host, &request(), None, Some(&mut person)).await;
        assert!(
            matches!(outcome, CliOutcome::Error { ref code, .. } if code == "host_key_not_trusted"),
            "{outcome:?}"
        );
        assert_eq!(host.trusts, vec![None], "no second call");
    }

    #[tokio::test]
    async fn without_a_terminal_needs_trust_is_returned_and_a_given_token_is_sent() {
        let mut host = Scripted {
            answers: vec![needs_trust()],
            trusts: Vec::new(),
        };
        let outcome = run_add(&mut host, &request(), None, None).await;
        assert!(
            matches!(outcome, CliOutcome::NeedsApproval { .. }),
            "{outcome:?}"
        );

        let mut host = Scripted {
            answers: vec![connected()],
            trusts: Vec::new(),
        };
        let outcome = run_add(&mut host, &request(), Some(TOKEN), None).await;
        assert!(matches!(outcome, CliOutcome::Applied(_)), "{outcome:?}");
        assert_eq!(host.trusts, vec![Some(TOKEN.to_owned())]);
    }
}
