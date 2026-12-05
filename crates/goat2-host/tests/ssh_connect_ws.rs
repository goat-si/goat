//! Add a machine over SSH through a live host (lane goat2_ssh_fleet_connect): the `sshConnect` capability, the three
//! commands on the host's command path with a scripted OpenSSH, list replay rules and the phone refusal.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    ClientFrame, SshConnectFailure, SshConnectOutcome, SshConnectStep, SshHostSource,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::ssh::connect::SshConnector;
use goat2_host::ssh::host_key::SshRunner;
use goat2_host::ssh::host_prepare::{SshExecOutput, SshTransportError};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::phone::phone_frame_allowed;

const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

/// OpenSSH for one host `devbox` (10.0.0.5:2222) whose key nobody trusts yet.
struct ScriptedSsh {
    home: std::path::PathBuf,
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
                // What OpenSSH resolves through GOAT's Include once the pin is written.
                let pin = self
                    .home
                    .join(format!(".ssh/goat2-hosts/{dest}.known_hosts"));
                return Ok(reply(
                    0,
                    &format!(
                        "hostname 10.0.0.5\nport 2222\nuser jun\nhostkeyalias {dest}\nuserknownhostsfile {}\nglobalknownhostsfile /dev/null\nstricthostkeychecking true\nupdatehostkeys false\n",
                        pin.display()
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

fn open_test_host(dir: &Path) -> Host {
    let (store, _) = LaneAStore::open(dir).unwrap();
    let engine = Arc::new(FakeEngine::new(FakeScript::default()));
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "test-ui-token".into(),
        dir.display().to_string(),
    );
    let stall = StallRecorder::open(dir).unwrap();
    Host::open(opts, Arc::new(store), engine, stall).unwrap()
}

#[tokio::test]
async fn add_a_machine_runs_on_the_host_command_path() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".ssh")).unwrap();
    std::fs::write(
        home.path().join(".ssh/config"),
        "Host devbox\n  HostName 10.0.0.5\n  Port 2222\n",
    )
    .unwrap();
    let host = open_test_host(dir.path());
    assert!(WsHost::serves_ssh_connect(&host), "host_status.sshConnect");
    let ssh = Arc::new(ScriptedSsh {
        home: home.path().to_path_buf(),
        calls: Mutex::default(),
    });
    host.set_ssh_connector(Arc::new(SshConnector::new(
        ssh.clone(),
        home.path().to_path_buf(),
        dir.path().join("ssh-scratch"),
    )));

    let list = |id: &str| ClientFrame::SshHostsList {
        req_id: id.into(),
        client_request_id: "list-1".into(),
    };
    let hosts = host
        .command(list("r1"))
        .await
        .expect("ssh_hosts_list")
        .ssh_hosts
        .expect("hosts");
    assert_eq!(hosts.hosts.len(), 1);
    assert_eq!(
        (hosts.hosts[0].target.as_str(), hosts.hosts[0].source),
        ("devbox", SshHostSource::SshConfig)
    );
    // The same id reads the files again (never a cached list).
    std::fs::write(home.path().join(".ssh/config"), "Host devbox\nHost build\n").unwrap();
    let again = host
        .command(list("r2"))
        .await
        .expect("ssh_hosts_list")
        .ssh_hosts
        .expect("hosts");
    assert_eq!(again.hosts.len(), 2);

    let first = host
        .command(ClientFrame::SshConnect {
            req_id: "r3".into(),
            client_request_id: "connect-1".into(),
            target: "devbox".into(),
            user: None,
            port: None,
            trust_token: None,
        })
        .await
        .expect("ssh_connect")
        .ssh_connect
        .expect("result");
    assert_eq!(first.outcome, SshConnectOutcome::NeedsTrust);
    assert_eq!(
        first.host_key.as_ref().unwrap().fingerprint,
        "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU"
    );
    let token = first.trust_token.clone().unwrap();

    // Approval pins the key, then the fleet step needs this machine's Pen, which a test host has none of.
    let second = host
        .command(ClientFrame::SshConnect {
            req_id: "r4".into(),
            client_request_id: "connect-2".into(),
            target: "devbox".into(),
            user: None,
            port: None,
            trust_token: Some(token),
        })
        .await
        .expect("ssh_connect")
        .ssh_connect
        .expect("result");
    assert_eq!(second.outcome, SshConnectOutcome::Failed, "{second:?}");
    let alias = second.alias.clone().unwrap();
    assert!(alias.starts_with("goat2-10-0-0-5-"), "{alias}");
    assert!(
        home.path()
            .join(format!(".ssh/goat2-hosts/{alias}.known_hosts"))
            .is_file()
    );
    assert!(matches!(
        second.step,
        SshConnectStep::SignIn
            | SshConnectStep::Reachability
            | SshConnectStep::HostKey
            | SshConnectStep::Join
    ));
    assert_ne!(second.failure, Some(SshConnectFailure::HostKeyUnverified));

    let forgot = host
        .command(ClientFrame::SshForget {
            req_id: "r5".into(),
            client_request_id: "forget-1".into(),
            alias: alias.clone(),
        })
        .await
        .expect("ssh_forget")
        .ssh_forget
        .expect("result");
    assert!(forgot.removed);
    assert!(
        !home
            .path()
            .join(format!(".ssh/goat2-hosts/{alias}.known_hosts"))
            .exists()
    );

    for frame in [
        list("r6"),
        ClientFrame::SshConnect {
            req_id: "r7".into(),
            client_request_id: "c7".into(),
            target: "devbox".into(),
            user: None,
            port: None,
            trust_token: None,
        },
        ClientFrame::SshForget {
            req_id: "r8".into(),
            client_request_id: "c8".into(),
            alias,
        },
    ] {
        assert!(
            !phone_frame_allowed(&frame),
            "phones never add machines: {frame:?}"
        );
    }
}
