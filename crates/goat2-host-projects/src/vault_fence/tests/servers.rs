//! The MCP servers of a session that runs without the fence.

use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Arc;

use goat2_contracts::{EngineConfig, ModelSelection, RuntimeModeKnown, ThreadId};
use goat2_engine_api::vault_fence::{FenceRequest, HostFence, ThreadFence, fence_for_this_thread};
use goat2_engine_api::{ExternalMcpTransport, McpEndpoint, ResolvedExternalMcpServer, SessionSpec};
use goat2_sandbox::FenceUnavailable;

use super::super::{VaultFence, fence_servers, has_fenced_servers};
use super::{Host, file};

fn installed(fence: &Arc<VaultFence>) -> ThreadFence {
    fence_for_this_thread(Some(fence.clone()))
}

fn spec(host: &Host, thread: &str, transports: Vec<ExternalMcpTransport>) -> SessionSpec {
    let work = host.home.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut spec = SessionSpec::new(
        ThreadId::new(thread),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "claudeAgent".into(),
            model_selection: ModelSelection {
                instance_id: "claudeAgent".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeModeKnown::FullAccess.into(),
            cwd: work.to_str().unwrap().into(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: "token".into(),
        },
    );
    let servers = transports
        .into_iter()
        .map(|transport| ResolvedExternalMcpServer {
            name: "notes".into(),
            provider_name: "notes_goat".into(),
            transport,
        });
    spec.external_mcp_servers = servers.collect();
    spec
}

fn program(command: &str, args: &[&str]) -> ExternalMcpTransport {
    ExternalMcpTransport::Stdio {
        command: command.into(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        env: BTreeMap::from([("KEY".into(), "value".into())]),
    }
}

fn web() -> ExternalMcpTransport {
    ExternalMcpTransport::Http {
        url: "https://mcp.example.invalid/mcp".into(),
        headers: BTreeMap::new(),
    }
}

#[tokio::test]
async fn programs_go_behind_the_fence_and_count_as_running_until_the_session_ends() {
    let host = Host::new();
    let fence = host.fence();
    let _installed = installed(&fence);
    let mut spec = spec(
        &host,
        "servers-1",
        vec![web(), program("npx", &["-y", "notes"])],
    );
    let held = fence_servers(&mut spec, &host.home.join("work"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(spec.external_mcp_servers[0].transport, web());
    let ExternalMcpTransport::Stdio { command, args, env } =
        &spec.external_mcp_servers[1].transport
    else {
        panic!("it stays a program");
    };
    assert_eq!(command, "/bin/sh");
    assert_eq!(args[args.len() - 4..], ["--", "npx", "-y", "notes"]);
    assert_eq!(env["KEY"], "value");
    let launcher = host.install.join("goat2-sandbox-exec");
    assert!(args.contains(&launcher.to_str().unwrap().to_owned()));
    let policy = args
        .iter()
        .find(|arg| arg.ends_with("policy.json"))
        .unwrap();
    let policy = std::path::PathBuf::from(policy);
    assert!(policy.is_file() && policy.starts_with(&host.data));

    // An install or an update waits for them, and nobody takes the thread itself for fenced.
    assert!(has_fenced_servers("servers-1") && !fence.is_fenced("servers-1"));
    assert!(fence.hold_for_install().is_none());
    drop(held);
    assert!(!has_fenced_servers("servers-1") && !policy.exists());
    assert!(fence.hold_for_install().is_some());
}

#[tokio::test]
async fn nothing_changes_without_a_fence_or_behind_it() {
    let host = Host::new();
    let programs = || vec![program("npx", &["notes"])];
    let mut plain = spec(&host, "servers-2", programs());
    let before = plain.external_mcp_servers.clone();
    assert!(
        fence_servers(&mut plain, &host.home.join("work"))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(plain.external_mcp_servers, before);

    let fence = host.fence();
    let _installed = installed(&fence);
    // The agent starts them, so they have its fence.
    let request = FenceRequest::new("/launcher", *b"{}");
    let mut fenced = spec(&host, "servers-2", programs()).with_vault_fence(Some(request));
    assert!(
        fence_servers(&mut fenced, &host.home.join("work"))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(fenced.external_mcp_servers, before);
    let mut remote = spec(&host, "servers-2", vec![web()]);
    assert!(
        fence_servers(&mut remote, &host.home.join("work"))
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_machine_that_cannot_fence_starts_them_as_before_and_a_failure_says_why() {
    let programs = || vec![program("npx", &["notes"])];
    let host = Host::new();
    host.answers(Err("system_unsupported"));
    let fence = host.fence();
    let answer = {
        let _installed = installed(&fence);
        fence_servers(
            &mut spec(&host, "servers-3", programs()),
            &host.home.join("work"),
        )
        .await
    };
    let cannot = matches!(
        fence.for_session(&super::session("t")),
        super::super::SessionFence::Unavailable(FenceUnavailable::SystemUnsupported)
    );
    assert!(if cannot {
        answer.unwrap().is_none()
    } else {
        answer.is_err()
    });

    let host = Host::new();
    host.answers(Err("timed_out"));
    let _installed = installed(&host.fence());
    let error = fence_servers(
        &mut spec(&host, "servers-3", programs()),
        &host.home.join("work"),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("MCP servers") && error.contains("Vault fence"),
        "{error}"
    );
    assert!(!has_fenced_servers("servers-3"));
}

/// Needs the launcher of this checkout.
#[tokio::test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
async fn the_real_launcher_keeps_such_a_server_out_of_the_data_folder() {
    let host = Host::new();
    file(&host.data.join("secrets/a"), "canary");
    let fence = VaultFence::new(host.with_the_real_launcher());
    let _installed = installed(&fence);
    let secret = host.data.join("secrets/a");
    let script = r#"read -r line; echo "$line $KEY"; cat "$0"; ls -d /dev/fd/3"#;
    let server = program("sh", &["-c", script, secret.to_str().unwrap()]);
    let mut spec = spec(&host, "servers-4", vec![server]);
    let run = |spec: &SessionSpec| {
        let ExternalMcpTransport::Stdio { command, args, env } =
            &spec.external_mcp_servers[0].transport
        else {
            panic!("a program");
        };
        let mut child = Command::new(command)
            .args(args)
            .envs(env)
            .current_dir(host.home.join("work"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::io::Write::write_all(child.stdin.as_mut().unwrap(), b"hello\n").unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    assert!(
        run(&spec).contains("canary"),
        "without the fence it reads the file"
    );
    let _held = fence_servers(&mut spec, &host.home.join("work"))
        .await
        .unwrap()
        .unwrap();
    for _ in 0..2 {
        assert_eq!(run(&spec), "hello value\n");
    }
}
