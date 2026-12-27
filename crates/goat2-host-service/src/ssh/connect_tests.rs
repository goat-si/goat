use std::sync::Mutex as StdMutex;

use goat2_contracts::{SshHostPrepareStage, SshHostPrepareStatus};

use super::super::host_prepare::{SshExecOutput, SshTransportError};
use super::super::pin::hosts_dir;
use super::*;

const KEY_A: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
const KEY_B: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIA6Ze0Q3ROCVCLRfuWSMJr1sbzdEoTLAnjedXg3kWl4P";

/// A scripted OpenSSH: `-G` answers from `hosts`, probes answer from `key_state`, collection writes `key`, sign-in
/// answers from `sign_in_ok`. GOAT's own aliases resolve to their pin once written.
struct FakeSsh {
    home: PathBuf,
    hosts: StdMutex<HashMap<String, (String, u16, String)>>,
    key_state: StdMutex<&'static str>,
    key: StdMutex<&'static str>,
    sign_in_ok: StdMutex<bool>,
    goat_hostname: StdMutex<Option<String>>,
    identity_ok: StdMutex<bool>,
    node_id: StdMutex<&'static str>,
    windows_node_id: StdMutex<Option<&'static str>>,
    /// The host is native Windows: cmd.exe refuses POSIX commands, PowerShell answers.
    windows: StdMutex<bool>,
    /// Git Bash on Windows: POSIX command succeeds (e.g. with a stray id), PowerShell also answers.
    git_bash_windows: StdMutex<bool>,
    calls: StdMutex<Vec<Vec<String>>>,
}

impl FakeSsh {
    fn new(home: &std::path::Path) -> Arc<Self> {
        Arc::new(Self {
            home: home.to_path_buf(),
            hosts: StdMutex::new(HashMap::from([
                (
                    "devbox".to_owned(),
                    ("10.0.0.5".to_owned(), 2222, "jun".to_owned()),
                ),
                (
                    "jun@10.0.0.5".to_owned(),
                    ("10.0.0.5".to_owned(), 2222, "jun".to_owned()),
                ),
                (
                    "goat2-pen-mini".to_owned(),
                    ("goat2-pen-mini".to_owned(), 22, "jun".to_owned()),
                ),
            ])),
            key_state: StdMutex::new("unknown"),
            key: StdMutex::new(KEY_A),
            sign_in_ok: StdMutex::new(true),
            goat_hostname: StdMutex::new(None),
            identity_ok: StdMutex::new(true),
            node_id: StdMutex::new("pen-new"),
            windows_node_id: StdMutex::new(None),
            windows: StdMutex::new(false),
            git_bash_windows: StdMutex::new(false),
            calls: StdMutex::default(),
        })
    }
    fn calls_with(&self, needle: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.iter().any(|a| a == needle))
            .count()
    }
}

fn ok(stdout: String) -> SshExecOutput {
    SshExecOutput {
        exit_code: 0,
        stdout,
        stderr: String::new(),
    }
}
fn err(stderr: &str) -> SshExecOutput {
    SshExecOutput {
        exit_code: 255,
        stdout: String::new(),
        stderr: stderr.into(),
    }
}

/// The script inside \`powershell.exe ... -EncodedCommand <base64 of UTF-16LE>\`, or None for any other command.
fn powershell_script(cmd: &str) -> Option<String> {
    use base64::Engine as _;
    let b64 = cmd.strip_prefix("powershell.exe ")?.rsplit(' ').next()?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16(&units).ok()
}

#[async_trait]
impl SshRunner for FakeSsh {
    async fn ssh(
        &self,
        args: Vec<String>,
        _t: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        self.calls.lock().unwrap().push(args.clone());
        let dest = args
            .iter()
            .skip_while(|a| *a != "--")
            .nth(1)
            .cloned()
            .unwrap_or_default();
        if args.first().map(String::as_str) == Some("-G") {
            let pin = hosts_dir(&self.home).join(format!("{dest}.known_hosts"));
            if dest.starts_with("goat2-") && !dest.starts_with("goat2-pen-") {
                let conf =
                    std::fs::read_to_string(hosts_dir(&self.home).join(format!("{dest}.conf")))
                        .unwrap_or_default();
                let get = |k: &str| {
                    conf.lines()
                        .find_map(|l| l.trim().strip_prefix(k).map(|v| v.trim().to_owned()))
                        .unwrap_or_default()
                };
                return Ok(ok(format!(
                    "hostname {}\nport {}\nuser {}\nhostkeyalias {dest}\nuserknownhostsfile {}\nglobalknownhostsfile {}\nstricthostkeychecking true\nupdatehostkeys false\n",
                    self.goat_hostname
                        .lock()
                        .unwrap()
                        .clone()
                        .unwrap_or_else(|| get("HostName ")),
                    get("Port "),
                    get("User "),
                    pin.display(),
                    super::super::host_key::NULL_FILE
                )));
            }
            let hosts = self.hosts.lock().unwrap();
            let Some((h, p, u)) = hosts.get(&dest) else {
                return Ok(err("bad"));
            };
            return Ok(ok(format!(
                "hostname {h}\nport {p}\nuser {u}\nhostkeyalias none\nstricthostkeychecking ask\n"
            )));
        }
        if args
            .last()
            .is_some_and(|a| a.ends_with("goat2-pen identity --json"))
        {
            if !*self.identity_ok.lock().unwrap() {
                return Ok(err("goat2-pen: command not found"));
            }
            if *self.windows.lock().unwrap() && !*self.git_bash_windows.lock().unwrap() {
                return Ok(SshExecOutput {
                    exit_code: 1,
                    stdout: String::new(),
                    stderr: "'PATH' is not recognized as an internal or external command,\r\noperable program or batch file.\r\n".into(),
                });
            }
            let node = if dest == "goat2-pen-mini" {
                "pen-mini"
            } else {
                *self.node_id.lock().unwrap()
            };
            return Ok(ok(format!("{{\"nodeId\":\"{node}\",\"signPub\":\"x\"}}\n")));
        }
        if let Some(script) = args.last().and_then(|a| powershell_script(a))
            && script.contains("identity --json")
        {
            if !*self.windows.lock().unwrap() {
                return Ok(SshExecOutput {
                    exit_code: 127,
                    stdout: String::new(),
                    stderr: "sh: 1: powershell.exe: not found\n".into(),
                });
            }
            let node = self
                .windows_node_id
                .lock()
                .unwrap()
                .unwrap_or_else(|| *self.node_id.lock().unwrap());
            return Ok(ok(format!(
                "{{\"nodeId\":\"{node}\",\"signPub\":\"x\"}}\r\n"
            )));
        }
        let pinned = dest.starts_with("goat2-") && !dest.starts_with("goat2-pen-");
        let collecting = args.iter().any(|a| a == "StrictHostKeyChecking=accept-new");
        if let Some(path) = args
            .iter()
            .find_map(|a| a.strip_prefix("UserKnownHostsFile="))
            .filter(|_| collecting)
        {
            let (h, p, _) = self.hosts.lock().unwrap().get(&dest).cloned().unwrap();
            let name = if p == 22 { h } else { format!("[{h}]:{p}") };
            let key = *self.key.lock().unwrap();
            std::fs::write(
                path.trim_matches('"'),
                format!("{name} ssh-ed25519 {key}\n"),
            )
            .unwrap();
            return Ok(err("Permission denied (none)."));
        }
        let state = if pinned {
            let pinned_key =
                std::fs::read_to_string(hosts_dir(&self.home).join(format!("{dest}.known_hosts")))
                    .unwrap_or_default();
            if pinned_key.contains(*self.key.lock().unwrap()) {
                "trusted"
            } else {
                "changed"
            }
        } else {
            *self.key_state.lock().unwrap()
        };
        let no_auth = args.iter().any(|a| a == "PreferredAuthentications=none");
        // cmd.exe and PowerShell know no `true`: the session starts, the command fails.
        let unknown_command = *self.windows.lock().unwrap()
            && !*self.git_bash_windows.lock().unwrap()
            && args.last().is_some_and(|a| a == "true");
        Ok(match state {
            "unknown" => err(
                "No ED25519 host key is known for x and you have requested strict checking.\nHost key verification failed.\n",
            ),
            "changed" => err(
                "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\nHost key verification failed.\n",
            ),
            "unreachable" => err("ssh: connect to host 10.0.0.5 port 2222: Connection refused\n"),
            _ if no_auth => err("jun@x: Permission denied (publickey)."),
            _ if *self.sign_in_ok.lock().unwrap() && unknown_command => SshExecOutput {
                exit_code: 1,
                stdout: String::new(),
                stderr: "'true' is not recognized as an internal or external command,\r\noperable program or batch file.\r\n".into(),
            },
            _ if *self.sign_in_ok.lock().unwrap() => ok(String::new()),
            _ => err("jun@x: Permission denied (publickey)."),
        })
    }
}

#[derive(Default)]
struct FakeJoin {
    members: StdMutex<Vec<(String, MachineRef)>>,
    joins: StdMutex<Vec<(String, Option<String>)>>,
    options: StdMutex<Vec<Vec<String>>>,
    invites: StdMutex<usize>,
    fail_prepare: StdMutex<Option<(SshHostPrepareStage, String)>>,
    /// The host answers /health although fail_prepare failed the run.
    healthy_anyway: bool,
    /// pen-new shows up in the fleet this long after the run (its join was still going).
    joins_later: Option<Duration>,
    late_member: StdMutex<Option<Instant>>,
    reject_duplicate_join: StdMutex<bool>,
    joins_fleet: bool,
    windows: bool,
}

#[async_trait]
impl FleetJoin for FakeJoin {
    async fn invite(&self) -> Result<String, String> {
        *self.invites.lock().unwrap() += 1;
        Ok("join-code-secret".into())
    }
    async fn prepare(
        &self,
        alias: &str,
        options: Vec<String>,
        join_code: Option<String>,
    ) -> SshHostPrepareResult {
        self.joins
            .lock()
            .unwrap()
            .push((alias.to_owned(), join_code.clone()));
        self.options.lock().unwrap().push(options);
        if *self.reject_duplicate_join.lock().unwrap()
            && join_code.is_some()
            && self
                .members
                .lock()
                .unwrap()
                .iter()
                .any(|(pen, _)| pen == "pen-new")
        {
            return SshHostPrepareResult {
                host: alias.into(),
                status: SshHostPrepareStatus::Failed,
                stage: SshHostPrepareStage::Install,
                version: Some("0.1.20".into()),
                os: Some(if self.windows { "windows" } else { "linux" }.into()),
                arch: Some("x64".into()),
                server_healthy: false,
                providers_diagnosed: vec![],
                error: Some(
                    "this node is already in a mesh with 2 members; goat2-pen leave first".into(),
                ),
                service_mode: None,
            };
        }
        if self.joins_fleet {
            let mut members = self.members.lock().unwrap();
            if !members.iter().any(|(pen, _)| pen == "pen-new") {
                members.push((
                    "pen-new".into(),
                    goat2_fleet::machine_ref("dev-new", "devbox").unwrap(),
                ));
            }
        }
        if let Some(later) = self.joins_later {
            *self.late_member.lock().unwrap() = Some(Instant::now() + later);
        }
        if let Some((stage, error)) = self.fail_prepare.lock().unwrap().clone() {
            return SshHostPrepareResult {
                host: alias.into(),
                status: SshHostPrepareStatus::Failed,
                stage,
                version: Some("0.1.20".into()),
                os: Some(if self.windows { "windows" } else { "linux" }.into()),
                arch: Some("x64".into()),
                server_healthy: self.healthy_anyway,
                providers_diagnosed: vec![],
                error: Some(error),
                service_mode: None,
            };
        }
        SshHostPrepareResult {
            host: alias.into(),
            status: SshHostPrepareStatus::Ready,
            stage: SshHostPrepareStage::Complete,
            version: Some("0.1.20".into()),
            os: Some(if self.windows { "windows" } else { "linux" }.into()),
            arch: Some("x64".into()),
            server_healthy: true,
            providers_diagnosed: vec![],
            error: None,
            service_mode: None,
        }
    }
    fn members(&self) -> Vec<(String, MachineRef)> {
        let mut members = self.members.lock().unwrap().clone();
        if self
            .late_member
            .lock()
            .unwrap()
            .is_some_and(|at| Instant::now() >= at)
        {
            members.push((
                "pen-new".into(),
                goat2_fleet::machine_ref("dev-new", "devbox").unwrap(),
            ));
        }
        members
    }
}

fn setup() -> (tempfile::TempDir, Arc<FakeSsh>, SshConnector, FakeJoin) {
    let home = tempfile::tempdir().unwrap();
    super::super::pin::test_ssh_dir(home.path());
    std::fs::write(home.path().join(".ssh/config"), "Host devbox\n  HostName 10.0.0.5\n  Port 2222\n  User jun\nInclude ~/.ssh/goat2-pen/config\n").unwrap();
    std::fs::create_dir_all(home.path().join(".ssh/goat2-pen")).unwrap();
    std::fs::write(
        home.path().join(".ssh/goat2-pen/config"),
        "Host goat2-pen-mini\n",
    )
    .unwrap();
    let ssh = FakeSsh::new(home.path());
    let connector = SshConnector::new(
        ssh.clone(),
        home.path().to_path_buf(),
        home.path().join("scratch"),
    );
    let join = FakeJoin {
        joins_fleet: true,
        ..FakeJoin::default()
    };
    (home, ssh, connector, join)
}

#[tokio::test]
async fn an_address_is_reviewed_pinned_installed_and_joined() {
    let (home, ssh, connector, join) = setup();
    let first = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await;
    assert_eq!(first.outcome, SshConnectOutcome::NeedsTrust, "{first:?}");
    let key = first.host_key.clone().unwrap();
    assert_eq!(
        key.fingerprint,
        "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU"
    );
    assert_eq!(key.algorithm, "ssh-ed25519");
    let token = first.trust_token.clone().unwrap();
    assert_eq!(token.len(), 32);
    let alias = first.alias.clone().unwrap();
    assert!(alias.starts_with("goat2-10-0-0-5-"));
    assert!(
        join.joins.lock().unwrap().is_empty(),
        "nothing installed before approval"
    );
    assert!(
        !hosts_dir(home.path())
            .join(format!("{alias}.known_hosts"))
            .exists(),
        "nothing pinned before approval"
    );

    let done = connector
        .connect(&join, "jun@10.0.0.5", None, None, Some(&token))
        .await;
    assert_eq!(done.outcome, SshConnectOutcome::Connected, "{done:?}");
    assert_eq!(done.alias.as_deref(), Some(alias.as_str()));
    assert_eq!(done.machine.unwrap().node_id, "dev-new");
    assert_eq!(done.host_key, None);
    assert_eq!(
        *join.joins.lock().unwrap(),
        vec![(alias.clone(), Some("join-code-secret".to_owned()))]
    );
    let pin = std::fs::read_to_string(hosts_dir(home.path()).join(format!("{alias}.known_hosts")))
        .unwrap();
    assert_eq!(pin, format!("{alias} ssh-ed25519 {KEY_A}\n"));
    assert!(
        std::fs::read_to_string(home.path().join(".ssh/config"))
            .unwrap()
            .starts_with("# Added by GOAT")
    );
    // Every collection and probe ran without signing in.
    assert_eq!(ssh.calls_with("StrictHostKeyChecking=accept-new"), 2);
    assert!(
        std::fs::read_dir(home.path().join("scratch"))
            .unwrap()
            .next()
            .is_none(),
        "scratch cleaned"
    );

    // The token was used once.
    let again = connector
        .connect(&join, "jun@10.0.0.5", None, None, Some(&token))
        .await;
    assert_eq!(again.failure, Some(SshConnectFailure::HostKeyUnverified));
    // A later connect reuses the pin without a new review.
    let reuse = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await;
    assert_eq!(reuse.outcome, SshConnectOutcome::Connected, "{reuse:?}");
}

#[tokio::test]
async fn approval_is_refused_for_another_request_endpoint_or_key_and_pins_nothing() {
    let (home, ssh, connector, join) = setup();
    // Another request.
    let t = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await
        .trust_token
        .unwrap();
    let r = connector
        .connect(&join, "devbox", None, None, Some(&t))
        .await;
    assert_eq!(
        r.failure,
        Some(SshConnectFailure::HostKeyUnverified),
        "{r:?}"
    );
    // The token is spent even by a refused use.
    let r = connector
        .connect(&join, "jun@10.0.0.5", None, None, Some(&t))
        .await;
    assert_eq!(r.failure, Some(SshConnectFailure::HostKeyUnverified));
    // Another endpoint (the config changed between review and approval).
    let t = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await
        .trust_token
        .unwrap();
    ssh.hosts.lock().unwrap().insert(
        "jun@10.0.0.5".into(),
        ("10.0.0.6".into(), 2222, "jun".into()),
    );
    let r = connector
        .connect(&join, "jun@10.0.0.5", None, None, Some(&t))
        .await;
    assert_eq!(
        r.failure,
        Some(SshConnectFailure::HostKeyUnverified),
        "{r:?}"
    );
    ssh.hosts.lock().unwrap().insert(
        "jun@10.0.0.5".into(),
        ("10.0.0.5".into(), 2222, "jun".into()),
    );
    // Another key between review and approval.
    let t = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await
        .trust_token
        .unwrap();
    *ssh.key.lock().unwrap() = KEY_B;
    let r = connector
        .connect(&join, "jun@10.0.0.5", None, None, Some(&t))
        .await;
    assert_eq!(
        r.failure,
        Some(SshConnectFailure::HostKeyUnverified),
        "{r:?}"
    );
    // A token that was never issued.
    let r = connector
        .connect(
            &join,
            "jun@10.0.0.5",
            None,
            None,
            Some("ffffffffffffffffffffffffffffffff"),
        )
        .await;
    assert_eq!(r.failure, Some(SshConnectFailure::HostKeyUnverified));
    assert!(
        !hosts_dir(home.path()).exists()
            || std::fs::read_dir(hosts_dir(home.path()))
                .unwrap()
                .next()
                .is_none()
    );
    assert!(join.joins.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_review_token_expires_after_ten_minutes() {
    let (_home, _ssh, connector, join) = setup();
    let t = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await
        .trust_token
        .unwrap();
    tokio::time::advance(TRUST_TOKEN_TTL + Duration::from_secs(1)).await;
    let r = connector
        .connect(&join, "jun@10.0.0.5", None, None, Some(&t))
        .await;
    assert_eq!(r.failure, Some(SshConnectFailure::HostKeyUnverified));
    assert_eq!(
        r.message.as_deref(),
        Some("This approval expired or was already used. Check the host again.")
    );
}

#[tokio::test]
async fn a_changed_key_is_refused_and_never_re_pinned() {
    let (home, ssh, connector, join) = setup();
    *ssh.key_state.lock().unwrap() = "changed";
    let r = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(r.failure, Some(SshConnectFailure::HostKeyChanged));
    assert!(r.fix.unwrap().contains("Verify the new fingerprint"));
    assert_eq!(
        ssh.calls_with("StrictHostKeyChecking=accept-new"),
        0,
        "no collection after a change"
    );

    // A pinned alias whose host now shows another key.
    *ssh.key_state.lock().unwrap() = "unknown";
    let t = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await
        .trust_token
        .unwrap();
    let alias = connector
        .connect(&join, "jun@10.0.0.5", None, None, Some(&t))
        .await
        .alias
        .unwrap();
    *ssh.key.lock().unwrap() = KEY_B;
    let r = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await;
    assert_eq!(r.failure, Some(SshConnectFailure::HostKeyChanged), "{r:?}");
    let pin = std::fs::read_to_string(hosts_dir(home.path()).join(format!("{alias}.known_hosts")))
        .unwrap();
    assert!(pin.contains(KEY_A) && !pin.contains(KEY_B));
}

#[tokio::test]
async fn a_trusted_config_alias_connects_without_review_or_pin() {
    let (home, ssh, connector, join) = setup();
    *ssh.key_state.lock().unwrap() = "trusted";
    let r = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(r.outcome, SshConnectOutcome::Connected, "{r:?}");
    assert_eq!(r.alias.as_deref(), Some("devbox"));
    assert!(!hosts_dir(home.path()).exists());
    assert_eq!(join.joins.lock().unwrap()[0].0, "devbox");
}

#[tokio::test]
async fn sign_in_refusal_says_how_to_add_the_key() {
    let (_home, ssh, connector, join) = setup();
    *ssh.key_state.lock().unwrap() = "trusted";
    *ssh.sign_in_ok.lock().unwrap() = false;
    let r = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(r.failure, Some(SshConnectFailure::AuthFailed));
    assert_eq!(r.step, SshConnectStep::SignIn);
    assert_eq!(r.fix.as_deref(), Some("ssh-copy-id devbox"));
    assert!(join.joins.lock().unwrap().is_empty());
}

#[tokio::test]
async fn unreachable_and_bad_addresses_fail_early() {
    let (_home, ssh, connector, join) = setup();
    *ssh.key_state.lock().unwrap() = "unreachable";
    let r = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(r.failure, Some(SshConnectFailure::Unreachable));
    assert!(r.message.unwrap().contains("Connection refused"));
    let r = connector
        .connect(&join, "-oProxyCommand=x", None, None, None)
        .await;
    assert_eq!(r.failure, Some(SshConnectFailure::InvalidTarget));
    assert_eq!(ssh.calls_with("-oProxyCommand=x"), 0, "never reaches ssh");
}

#[tokio::test]
async fn a_pen_alias_attaches_without_a_new_invite() {
    let (_home, ssh, connector, join) = setup();
    *ssh.key_state.lock().unwrap() = "trusted";
    let join = FakeJoin {
        joins_fleet: false,
        ..join
    };
    join.members.lock().unwrap().push((
        "pen-other".into(),
        goat2_fleet::machine_ref("dev-other", "other").unwrap(),
    ));
    join.members.lock().unwrap().push((
        "pen-mini".into(),
        goat2_fleet::machine_ref("dev-mini", "mini").unwrap(),
    ));
    let r = connector
        .connect(&join, "goat2-pen-mini", None, None, None)
        .await;
    assert_eq!(r.outcome, SshConnectOutcome::Connected, "{r:?}");
    assert_eq!(r.machine.unwrap().node_id, "dev-mini");
    assert_eq!(
        *join.joins.lock().unwrap(),
        vec![("goat2-pen-mini".to_owned(), None)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_host_that_never_joins_times_out() {
    let (_home, ssh, connector, join) = setup();
    *ssh.key_state.lock().unwrap() = "trusted";
    let join = FakeJoin {
        joins_fleet: false,
        ..join
    };
    let r = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(r.failure, Some(SshConnectFailure::JoinTimedOut));
    assert!(r.prepare.is_some());
}

#[tokio::test]
async fn forget_drops_the_pin_and_its_pending_reviews() {
    let (home, _ssh, connector, join) = setup();
    let first = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await;
    let alias = first.alias.unwrap();
    let t = first.trust_token.unwrap();
    assert_eq!(
        connector.forget(&alias).unwrap(),
        SshForgetResult {
            alias: alias.clone(),
            removed: false
        }
    );
    let r = connector
        .connect(&join, "jun@10.0.0.5", None, None, Some(&t))
        .await;
    assert_eq!(r.failure, Some(SshConnectFailure::HostKeyUnverified));
    let t = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await
        .trust_token
        .unwrap();
    connector
        .connect(&join, "jun@10.0.0.5", None, None, Some(&t))
        .await;
    assert!(connector.forget(&alias).unwrap().removed);
    assert!(
        !hosts_dir(home.path())
            .join(format!("{alias}.conf"))
            .exists()
    );
}

#[tokio::test]
async fn every_use_of_a_goat_alias_checks_the_pin_and_passes_it_to_ssh() {
    let (_home, ssh, connector, join) = setup();
    let t = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await
        .trust_token
        .unwrap();
    let done = connector
        .connect(&join, "jun@10.0.0.5", None, None, Some(&t))
        .await;
    assert_eq!(done.outcome, SshConnectOutcome::Connected, "{done:?}");
    let alias = done.alias.unwrap();
    let opts = join.options.lock().unwrap()[0].clone();
    assert!(
        opts.iter().any(|o| *o == format!("HostKeyAlias={alias}")),
        "{opts:?}"
    );
    assert!(opts.iter().any(|o| o.starts_with("UserKnownHostsFile=")));
    let calls = ssh.calls.lock().unwrap().clone();
    let identity: Vec<_> = calls
        .iter()
        .filter(|c| c.last().is_some_and(|a| a.ends_with("identity --json")))
        .collect();
    assert!(!identity.is_empty());
    assert!(
        identity
            .iter()
            .all(|c| c.iter().any(|o| *o == format!("HostKeyAlias={alias}")))
    );

    // An earlier ~/.ssh/config stanza now sends the alias to another host: GOAT refuses before any ssh to it.
    *ssh.goat_hostname.lock().unwrap() = Some("198.51.100.9".into());
    let before = join.joins.lock().unwrap().len();
    let r = connector.connect(&join, &alias, None, None, None).await;
    assert_eq!(
        r.failure,
        Some(SshConnectFailure::SshConfigConflict),
        "{r:?}"
    );
    let r = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await;
    assert_eq!(
        r.failure,
        Some(SshConnectFailure::SshConfigConflict),
        "{r:?}"
    );
    assert_eq!(
        join.joins.lock().unwrap().len(),
        before,
        "nothing installed"
    );
}

#[tokio::test]
async fn two_reviews_of_one_host_with_different_keys_pin_only_one() {
    let (home, ssh, connector, join) = setup();
    let t1 = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await
        .trust_token
        .unwrap();
    *ssh.key.lock().unwrap() = KEY_B;
    let t2 = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await
        .trust_token
        .unwrap();
    let (r1, r2) = tokio::join!(
        connector.connect(&join, "jun@10.0.0.5", None, None, Some(&t1)),
        connector.connect(&join, "jun@10.0.0.5", None, None, Some(&t2)),
    );
    // The host now shows key B: the review of key A no longer matches, the review of B pins it.
    assert_eq!(
        r1.failure,
        Some(SshConnectFailure::HostKeyUnverified),
        "{r1:?}"
    );
    assert_eq!(r2.outcome, SshConnectOutcome::Connected, "{r2:?}");
    let alias = r2.alias.unwrap();
    let pin = std::fs::read_to_string(hosts_dir(home.path()).join(format!("{alias}.known_hosts")))
        .unwrap();
    assert!(pin.contains(KEY_B) && !pin.contains(KEY_A));
    // The host goes back to key A: refused, never re-pinned.
    *ssh.key.lock().unwrap() = KEY_A;
    let r = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await;
    assert_eq!(r.failure, Some(SshConnectFailure::HostKeyChanged), "{r:?}");
}

#[tokio::test(start_paused = true)]
async fn without_the_hosts_own_identity_no_other_member_is_claimed() {
    let (_home, ssh, connector, join) = setup();
    *ssh.key_state.lock().unwrap() = "trusted";
    *ssh.identity_ok.lock().unwrap() = false;
    // pen-new joins the fleet during the install, but nothing proves it is this host.
    let r = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(r.failure, Some(SshConnectFailure::JoinTimedOut), "{r:?}");
    assert!(r.machine.is_none());
    assert!(r.message.unwrap().contains("Pen identity"));
}

/// A literal Host stanza placed before GOAT's Include shadows a GOAT alias: GOAT still treats the alias as its own,
/// checks it against the saved settings and refuses (review R2 P1).
#[tokio::test]
async fn an_earlier_user_stanza_cannot_take_over_a_goat_alias() {
    let (home, ssh, connector, join) = setup();
    let t = connector
        .connect(&join, "jun@10.0.0.5", None, None, None)
        .await
        .trust_token
        .unwrap();
    let alias = connector
        .connect(&join, "jun@10.0.0.5", None, None, Some(&t))
        .await
        .alias
        .unwrap();
    let config = home.path().join(".ssh/config");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!("Host {alias}\n  HostName 198.51.100.9\n{text}"),
    )
    .unwrap();
    *ssh.goat_hostname.lock().unwrap() = Some("198.51.100.9".into());
    *ssh.key_state.lock().unwrap() = "trusted";
    let before = join.joins.lock().unwrap().len();
    let r = connector.connect(&join, &alias, None, None, None).await;
    assert_eq!(
        r.failure,
        Some(SshConnectFailure::SshConfigConflict),
        "{r:?}"
    );
    assert_eq!(
        join.joins.lock().unwrap().len(),
        before,
        "nothing installed"
    );
}

/// A Windows OpenSSH host (cmd.exe as DefaultShell) is found by the Pen identity PowerShell reads; the POSIX
/// command would never answer there.
#[tokio::test(start_paused = true)]
async fn a_windows_host_is_found_by_its_pen_identity_read_through_powershell() {
    let (_home, ssh, connector, mut join) = setup();
    join.windows = true;
    *ssh.windows.lock().unwrap() = true;
    *ssh.key_state.lock().unwrap() = "trusted";
    let r = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(r.outcome, SshConnectOutcome::Connected, "{r:?}");
    assert_eq!(r.machine.unwrap().node_id, "dev-new");
    let calls = ssh.calls.lock().unwrap().clone();
    let identity: Vec<_> = calls
        .iter()
        .filter_map(|c| c.last().and_then(|a| powershell_script(a)))
        .filter(|s| s.contains("identity --json"))
        .collect();
    assert_eq!(identity.len(), 1, "{calls:?}");
    assert!(identity[0].contains("goat2-pen.exe"), "{}", identity[0]);
    assert!(
        !calls.iter().any(|c| c
            .last()
            .is_some_and(|a| a.ends_with("goat2-pen identity --json"))),
        "the POSIX identity command never runs on a Windows host"
    );
}

/// The POSIX Pen identity read names the node at the default data dir, whatever GOAT2_PEN_HOME the login inherits.
#[test]
fn the_posix_identity_read_sets_the_default_pen_home() {
    let src = include_str!("connect.rs");
    assert!(src.contains(r#"GOAT2_PEN_HOME="$HOME/.goat2/pen" goat2-pen identity --json"#));
}

/// R2 P1-a, Windows, end to end with real OpenSSH: what an older build left in goat2-hosts is made owner-only or
/// refused by connect itself before any ssh reads it. A conf another account may change is refused with GOAT's
/// reason and no ssh starts (OpenSSH would stop on it with "Bad permissions"); old files only this user, SYSTEM and
/// Administrators can change are made owner-only and connect goes on to the host (here a closed local port).
#[cfg(windows)]
#[tokio::test]
async fn windows_connect_secures_or_refuses_old_managed_files_before_any_ssh() {
    use super::super::host_key::ProcessSshRunner;
    use super::super::pin::{conf_text, pin_path};

    /// Real OpenSSH reading this test's ~/.ssh/config (Windows OpenSSH finds ~ from the profile, not HOME).
    struct RealSsh {
        config: PathBuf,
        inner: ProcessSshRunner,
        calls: StdMutex<usize>,
    }
    #[async_trait]
    impl SshRunner for RealSsh {
        async fn ssh(
            &self,
            args: Vec<String>,
            t: Duration,
        ) -> Result<SshExecOutput, SshTransportError> {
            *self.calls.lock().unwrap() += 1;
            let mut all = vec!["-F".to_owned(), self.config.to_string_lossy().into_owned()];
            all.extend(args);
            self.inner.ssh(all, t).await
        }
        fn ssh_program(&self) -> Result<PathBuf, SshTransportError> {
            self.inner.ssh_program()
        }
    }
    let icacls = |path: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new("icacls")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "icacls {args:?} failed");
    };
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let alias = "goat2-127-0-0-1-1a2b3c4d";
    let old_home = |loose_conf: bool| {
        let home = tempfile::tempdir().unwrap();
        super::super::pin::test_ssh_dir(home.path());
        let hosts = hosts_dir(home.path());
        std::fs::create_dir(&hosts).unwrap();
        // What a Windows profile gives a folder: SYSTEM and Administrators may change it too.
        icacls(
            &hosts,
            &[
                "/grant",
                "*S-1-5-18:(OI)(CI)F",
                "/grant",
                "*S-1-5-32-544:(OI)(CI)F",
            ],
        );
        let resolved = ResolvedSsh {
            hostname: "127.0.0.1".into(),
            port: closed,
            user: "ops".into(),
            ..ResolvedSsh::default()
        };
        let key = super::super::host_key::CollectedKey {
            algorithm: "ssh-ed25519".into(),
            key_base64: KEY_A.into(),
        };
        let conf = hosts.join(format!("{alias}.conf"));
        std::fs::write(&conf, conf_text(home.path(), alias, &resolved, &key)).unwrap();
        std::fs::write(
            pin_path(home.path(), alias),
            format!("{alias} ssh-ed25519 {KEY_A}\n"),
        )
        .unwrap();
        if loose_conf {
            icacls(&conf, &["/grant", "*S-1-1-0:M"]);
        }
        let config = home.path().join(".ssh").join("config");
        std::fs::write(&config, format!("Include {}/*.conf\n", hosts.display())).unwrap();
        let runner = Arc::new(RealSsh {
            config,
            inner: ProcessSshRunner {
                home: Some(home.path().to_path_buf()),
                ..ProcessSshRunner::default()
            },
            calls: StdMutex::new(0),
        });
        let connector = SshConnector::new(
            runner.clone(),
            home.path().to_path_buf(),
            home.path().join("scratch"),
        );
        (home, runner, connector)
    };
    let join = FakeJoin::default();

    // A conf another account may change: refused with GOAT's reason before any ssh.
    let (home, runner, connector) = old_home(true);
    let r = connector.connect(&join, alias, None, None, None).await;
    let message = r.message.clone().unwrap_or_default();
    assert!(!message.contains("Bad permissions"), "{r:?}");
    assert_eq!(
        r.failure,
        Some(SshConnectFailure::SshConfigConflict),
        "{r:?}"
    );
    assert!(message.contains("could have changed"), "{r:?}");
    assert_eq!(*runner.calls.lock().unwrap(), 0, "no ssh may start: {r:?}");
    drop(home);

    // Old files only this user, SYSTEM and Administrators may change: made owner-only, then connect reaches the host.
    let (home, runner, connector) = old_home(false);
    let r = connector.connect(&join, alias, None, None, None).await;
    let message = r.message.clone().unwrap_or_default();
    assert!(!message.contains("Bad permissions"), "{r:?}");
    assert_eq!(r.step, SshConnectStep::Reachability, "{r:?}");
    assert_eq!(r.failure, Some(SshConnectFailure::Unreachable), "{r:?}");
    assert!(*runner.calls.lock().unwrap() > 0);
    for path in [
        hosts_dir(home.path()),
        hosts_dir(home.path()).join(format!("{alias}.conf")),
        pin_path(home.path(), alias),
    ] {
        assert!(
            goat2_host_kit::owner_acl::is_owner_only(&path).unwrap(),
            "{} is not owner-only",
            path.display()
        );
    }
}

#[test]
fn token_generation_failure_does_not_panic() {
    let result = std::panic::catch_unwind(|| token_with(|_| Err("system random")));
    assert!(
        matches!(result, Ok(Err(_))),
        "random failure must return an error"
    );
}

/// Issue #5824: an ordinary pinned SSH alias whose first attempt joined Pen before failing
/// readiness retries cleanly without requesting a new invite or attempting a duplicate join.
#[tokio::test]
async fn retry_of_already_joined_ssh_alias_skips_invite_and_verifies_readiness() {
    let (_home, ssh, connector, join) = setup();
    *ssh.key_state.lock().unwrap() = "trusted";
    *join.reject_duplicate_join.lock().unwrap() = true;
    join.members.lock().unwrap().push((
        "pen-other".into(),
        goat2_fleet::machine_ref("dev-other", "other").unwrap(),
    ));

    // Attempt 1: joins Pen ("pen-new"), then fails readiness (HealthWait).
    *join.fail_prepare.lock().unwrap() = Some((
        SshHostPrepareStage::HealthWait,
        "remote host failed to become healthy within 60s: health endpoint not ready (HTTP_STATUS=000)"
            .into(),
    ));
    let first = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(first.outcome, SshConnectOutcome::Failed, "{first:?}");
    assert_eq!(first.failure, Some(SshConnectFailure::InstallFailed));
    assert_eq!(*join.invites.lock().unwrap(), 1);
    assert!(
        join.members
            .lock()
            .unwrap()
            .iter()
            .any(|(pen, _)| pen == "pen-new"),
        "first attempt joined Pen before readiness failed"
    );

    // Attempt 2 (retry after host becomes healthy): must detect existing fleet membership,
    // skip invite(), pass join_code = None, verify readiness, and return the exact member.
    *join.fail_prepare.lock().unwrap() = None;
    let retry = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(retry.outcome, SshConnectOutcome::Connected, "{retry:?}");
    assert_eq!(retry.alias.as_deref(), Some("devbox"));
    assert_eq!(retry.machine.unwrap().node_id, "dev-new");
    assert_eq!(
        *join.invites.lock().unwrap(),
        1,
        "retry must not request a new Pen invite"
    );
    assert_eq!(
        *join.joins.lock().unwrap(),
        vec![
            ("devbox".to_owned(), Some("join-code-secret".to_owned())),
            ("devbox".to_owned(), None),
        ]
    );
}

/// Issue #5824: retrying an already-joined host whose readiness still fails must still fail
/// instead of returning Connected.
#[tokio::test]
async fn retry_of_already_joined_host_still_gates_on_health_readiness() {
    let (_home, ssh, connector, join) = setup();
    *ssh.key_state.lock().unwrap() = "trusted";
    join.members.lock().unwrap().push((
        "pen-new".into(),
        goat2_fleet::machine_ref("dev-new", "devbox").unwrap(),
    ));
    *join.fail_prepare.lock().unwrap() = Some((
        SshHostPrepareStage::HealthWait,
        "remote host failed to become healthy".into(),
    ));

    let retry = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(retry.outcome, SshConnectOutcome::Failed, "{retry:?}");
    assert_eq!(retry.failure, Some(SshConnectFailure::InstallFailed));
    assert!(retry.prepare.is_some());
    assert_eq!(
        *join.invites.lock().unwrap(),
        0,
        "already-joined host skips invite even when readiness fails"
    );
    assert_eq!(
        *join.joins.lock().unwrap(),
        vec![("devbox".to_owned(), None)]
    );
}

/// Issue #5824 negative case: a host belonging to a different mesh (not in local fleet members)
/// still follows the invite path and preserves Pen's membership refusal.
#[tokio::test]
async fn host_in_unrelated_mesh_still_requests_invite_and_preserves_refusal() {
    let (_home, ssh, connector, join) = setup();
    *ssh.key_state.lock().unwrap() = "trusted";
    *ssh.node_id.lock().unwrap() = "pen-foreign";
    let join = FakeJoin {
        joins_fleet: false,
        ..join
    };
    join.members.lock().unwrap().push((
        "pen-other".into(),
        goat2_fleet::machine_ref("dev-other", "other").unwrap(),
    ));
    *join.fail_prepare.lock().unwrap() = Some((
        SshHostPrepareStage::Install,
        "this node is already in a mesh with 2 members; goat2-pen leave first".into(),
    ));

    let res = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(res.outcome, SshConnectOutcome::Failed, "{res:?}");
    assert_eq!(res.failure, Some(SshConnectFailure::InstallFailed));
    assert!(
        res.message
            .as_deref()
            .unwrap_or_default()
            .contains("already in a mesh"),
        "{res:?}"
    );
    assert_eq!(*join.invites.lock().unwrap(), 1);
    assert_eq!(
        *join.joins.lock().unwrap(),
        vec![("devbox".to_owned(), Some("join-code-secret".to_owned()))]
    );
}

/// A-Gate P1: on a Windows host (including Git Bash where POSIX may return a different/stray
/// node id), pre-invite membership detection must still check the Windows PowerShell identity.
#[tokio::test]
async fn retry_of_already_joined_windows_git_bash_host_falls_back_to_powershell_identity() {
    let (_home, ssh, connector, mut join) = setup();
    join.windows = true;
    join.joins_fleet = false;
    *join.reject_duplicate_join.lock().unwrap() = true;
    *ssh.windows.lock().unwrap() = true;
    *ssh.git_bash_windows.lock().unwrap() = true;
    *ssh.key_state.lock().unwrap() = "trusted";
    *ssh.node_id.lock().unwrap() = "pen-gitbash-stray";
    *ssh.windows_node_id.lock().unwrap() = Some("pen-new");
    join.members.lock().unwrap().push((
        "pen-new".into(),
        goat2_fleet::machine_ref("dev-new", "devbox").unwrap(),
    ));

    let res = connector.connect(&join, "devbox", None, None, None).await;
    assert_eq!(res.outcome, SshConnectOutcome::Connected, "{res:?}");
    assert_eq!(res.machine.unwrap().node_id, "dev-new");
    assert_eq!(*join.invites.lock().unwrap(), 0);
    assert_eq!(
        *join.joins.lock().unwrap(),
        vec![("devbox".to_owned(), None)]
    );
}

/// Pure-read guard: POSIX and Windows Pen identity probes check that `identity.json` exists
/// before running `goat2-pen identity --json`, so probing an unjoined host never mints keys.
#[test]
fn identity_reads_require_existing_identity_file() {
    let posix_src = include_str!("connect.rs");
    let posix_guard = posix_src
        .find(r#"[ -f "$HOME/.goat2/pen/identity.json" ] &&"#)
        .expect("POSIX identity.json guard");
    let posix_cmd = posix_src
        .find(r#"GOAT2_PEN_HOME="$HOME/.goat2/pen" goat2-pen identity --json"#)
        .expect("POSIX identity command");
    assert!(
        posix_guard < posix_cmd,
        "POSIX guard must precede identity read"
    );
    let win_cmd = super::super::host_prepare::windows_pen_identity_command(
        super::super::host_prepare::DEFAULT_DATA_DIR,
    )
    .unwrap();
    let win_script = powershell_script(&win_cmd).unwrap();
    let win_guard = win_script
        .find("Test-Path -LiteralPath (Join-Path $env:GOAT2_PEN_HOME 'identity.json')")
        .expect(&win_script);
    let win_identity = win_script.find("identity --json").expect(&win_script);
    assert!(
        win_guard < win_identity,
        "Windows guard must precede identity read: {win_script}"
    );
}

/// What the transport reports when the ssh of the install is stopped at its time limit.
fn install_timed_out() -> (SshHostPrepareStage, String) {
    (
        SshHostPrepareStage::Install,
        SshTransportError::TimedOut("ssh command on 'devbox' timed out after 120s".into())
            .to_string(),
    )
}

/// goat2-releases#3: the install ran into its 120 s limit while the Windows host went on to start and join. Connect
/// asks the fleet before it reports the timeout: a host that is healthy and joins, at once or a little later, is
/// connected.
#[tokio::test(start_paused = true)]
async fn an_install_timeout_is_checked_against_the_fleet_before_it_is_reported() {
    for joins_later in [None, Some(Duration::from_secs(20))] {
        let (_home, ssh, connector, join) = setup();
        *ssh.key_state.lock().unwrap() = "trusted";
        *ssh.windows.lock().unwrap() = true;
        let join = FakeJoin {
            windows: true,
            healthy_anyway: true,
            joins_fleet: joins_later.is_none(),
            joins_later,
            fail_prepare: StdMutex::new(Some(install_timed_out())),
            ..join
        };
        let r = connector.connect(&join, "devbox", None, None, None).await;
        assert_eq!(
            r.outcome,
            SshConnectOutcome::Connected,
            "{joins_later:?}: {r:?}"
        );
        assert_eq!(r.machine.unwrap().node_id, "dev-new");
        let prepare = r.prepare.unwrap();
        assert_eq!(prepare.status, SshHostPrepareStatus::Ready);
        assert_eq!(prepare.error, None);
        assert_eq!(join.joins.lock().unwrap().len(), 1, "one install, no retry");
    }
}

/// The provider diagnosis runs last, on a host that is installed, healthy and joined: a CLI that hangs there does not
/// undo the join. The machine is connected, and the result still says that its CLIs were not checked.
#[tokio::test(start_paused = true)]
async fn a_provider_diagnosis_timeout_connects_the_joined_host_and_stays_visible() {
    let timeout = SshTransportError::TimedOut("ssh command on 'devbox' timed out after 30s".into())
        .to_string();
    for joins_fleet in [true, false] {
        let (_home, ssh, connector, join) = setup();
        *ssh.key_state.lock().unwrap() = "trusted";
        let join = FakeJoin {
            healthy_anyway: true,
            joins_fleet,
            fail_prepare: StdMutex::new(Some((
                SshHostPrepareStage::ProviderDiagnosis,
                timeout.clone(),
            ))),
            ..join
        };
        let r = connector.connect(&join, "devbox", None, None, None).await;
        let outcome = if joins_fleet {
            SshConnectOutcome::Connected
        } else {
            SshConnectOutcome::Failed
        };
        assert_eq!(r.outcome, outcome, "{r:?}");
        let prepare = r.prepare.unwrap();
        assert_eq!(prepare.status, SshHostPrepareStatus::Failed);
        assert_eq!(prepare.stage, SshHostPrepareStage::ProviderDiagnosis);
        assert_eq!(prepare.error.as_deref(), Some(timeout.as_str()));
    }
}

/// The check never turns a real failure into success: a host that never joins, one that is not healthy, and an
/// installer that failed by itself keep their own error.
#[tokio::test(start_paused = true)]
async fn an_unproven_install_timeout_still_fails_with_its_own_reason() {
    let refused = (
        SshHostPrepareStage::Install,
        "remote installer failed (exit 1): checksum mismatch".to_owned(),
    );
    for (failure, healthy_anyway, joins_fleet, waits) in [
        (install_timed_out(), true, false, true),
        (install_timed_out(), false, true, false),
        (refused, true, true, false),
    ] {
        let (_home, ssh, connector, join) = setup();
        *ssh.key_state.lock().unwrap() = "trusted";
        let join = FakeJoin {
            healthy_anyway,
            joins_fleet,
            fail_prepare: StdMutex::new(Some(failure.clone())),
            ..join
        };
        let started = Instant::now();
        let r = connector.connect(&join, "devbox", None, None, None).await;
        assert_eq!(
            r.failure,
            Some(SshConnectFailure::InstallFailed),
            "{failure:?}: {r:?}"
        );
        assert!(r.message.unwrap().starts_with(&failure.1), "{failure:?}");
        assert_eq!(r.prepare.unwrap().status, SshHostPrepareStatus::Failed);
        assert_eq!(started.elapsed() >= JOIN_WAIT, waits, "{failure:?}");
    }
}

/// The last look before a join timeout reads the host's Pen identity again: the one read first may be from before
/// the join finished.
#[tokio::test(start_paused = true)]
async fn the_last_look_before_a_join_timeout_reads_the_identity_again() {
    let (_home, ssh, connector, join) = setup();
    *ssh.key_state.lock().unwrap() = "trusted";
    *ssh.node_id.lock().unwrap() = "pen-before-the-join";
    let changed = ssh.clone();
    let change = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await; // discipline-allow: test-fixed-sleep paused clock, no real wait
        *changed.node_id.lock().unwrap() = "pen-new";
    });
    let r = connector.connect(&join, "devbox", None, None, None).await;
    change.await.unwrap();
    assert_eq!(r.outcome, SshConnectOutcome::Connected, "{r:?}");
    assert_eq!(r.machine.unwrap().node_id, "dev-new");
}
