//! The servers of a fenced session, from the host's decision to the event reader.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{EngineConfig, HostSettings, ModelSelection, RuntimeModeKnown, ThreadId};
use goat2_engine_api::vault_fence::{
    FenceRequest, FencedCommand, VaultFenceSupport, compile_profile, probe_machine,
};
use goat2_engine_api::{ExternalMcpTransport, McpEndpoint, ResolvedExternalMcpServer, SessionSpec};
use goat2_host_mcp::events::{McpEventsQuery, global_mcp_event_bus};
use serde_json::{Value, json};

use super::{TEST_BRIDGE, apply};
use crate::projects::vault_fence::{
    FenceConfig, HostEnv, Running, SessionFence, SessionInput, VaultFence, fence_servers,
    has_fenced_servers, mcp_cache_folder,
};

fn spec(server: &str, command: &Path, env: BTreeMap<String, String>) -> SessionSpec {
    let mut spec = SessionSpec::new(
        ThreadId::new("t1"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeModeKnown::FullAccess.into(),
            cwd: "/work".into(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: "token".into(),
        },
    );
    spec.external_mcp_servers = vec![ResolvedExternalMcpServer {
        name: server.into(),
        provider_name: format!("{server}_goat"),
        transport: ExternalMcpTransport::Stdio {
            command: command.to_str().unwrap().into(),
            args: Vec::new(),
            env,
        },
    }];
    spec
}

fn launch(spec: &SessionSpec) -> (&str, &[String], &BTreeMap<String, String>) {
    match &spec.external_mcp_servers[0].transport {
        ExternalMcpTransport::Stdio { command, args, env } => (command, args, env),
        ExternalMcpTransport::Http { .. } => panic!("stdio expected"),
    }
}

fn after<'a>(args: &'a [String], flag: &str) -> &'a Path {
    let at = args.iter().position(|arg| arg == flag).unwrap();
    Path::new(&args[at + 1])
}

/// The kinds of the events that the host has from a server.
fn events_of(server: &str) -> Vec<Value> {
    let page = global_mcp_event_bus().poll(&McpEventsQuery {
        server: Some(server.into()),
        ..McpEventsQuery::default()
    });
    page.events.iter().map(|event| json!(event.kind)).collect()
}

#[test]
fn the_servers_and_the_event_reader_of_a_fenced_session_use_the_same_folder() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let bridge = PathBuf::from("/opt/goat/bin/goat2-acp-mcp-bridge");
    TEST_BRIDGE.lock().unwrap().insert(data.into(), bridge);
    let shared = data.join("cache/mcp-lazy");
    let own = mcp_cache_folder(data, "t1").unwrap();
    std::fs::create_dir_all(&own).unwrap();
    let fence = FenceRequest::new("/opt/goat/bin/goat2-sandbox-exec", *b"policy");
    for (server, fence, folder, seen) in [
        ("sv6b-unfenced", None, &shared, 0),
        ("sv6b-fenced", Some(fence), &own, 1),
    ] {
        let mut spec = spec(server, Path::new("notes"), BTreeMap::new()).with_vault_fence(fence);
        apply(data, &HostSettings::default(), "codex", &mut spec);
        let (_, args, _) = launch(&spec);
        let spool = after(args, "--events-spool");
        assert_eq!(after(args, "--cache").parent(), Some(folder.as_path()));
        assert_eq!(spool, folder.join("mcp-events.jsonl"));
        let line = json!({"serverName": server, "kind": "notification"});
        std::fs::write(spool, format!("{line}\n")).unwrap();
        // The shared folder is read once per host, from its start, and not because of a session.
        assert_eq!(events_of(server).len(), seen, "{server}");
    }
    assert!(data.join("keys/mcp-lazy.key").is_file());
}

/// Says in answer to a call what it can read of its own folder, another session's, the shared one and the key.
const SERVER: &str = r#"#!/bin/sh
while read -r line; do
  id=$(printf '%s' "$line" | sed -nE 's/.*"id":("[^"]*"|[0-9]+).*/\1/p')
  case "$line" in
    *'"initialize"'*) result='{"protocolVersion":"2025-06-18","capabilities":{"tools":{"listChanged":true}},"serverInfo":{"name":"notes","version":"1"}}' ;;
    *'"tools/list"'*) result='{"tools":[{"name":"look","inputSchema":{"type":"object"}}]}' ;;
    *'"tools/call"'*)
      echo '{"jsonrpc":"2.0","method":"notifications/resources/list_changed"}'
      seen=
      for file in $LOOK; do
        if cat "$file" >/dev/null 2>&1; then seen="$seen yes"; else seen="$seen no"; fi
      done
      result='{"content":[{"type":"text","text":"'$seen'"}]}' ;;
    *) continue ;;
  esac
  printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
done
"#;

/// Runs the on-demand launch of `spec` as an engine would and returns what the server could read.
fn ask(spec: &SessionSpec, work: &Path) -> String {
    let (command, args, env) = launch(spec);
    let mut child = match &spec.vault_fence {
        Some(request) => {
            let mut fenced = FencedCommand::new(request.clone(), command)
                .args(args)
                .keep_stdin();
            fenced.as_std_mut().envs(env).current_dir(work);
            fenced.spawn_std().unwrap().confirm_blocking().unwrap()
        }
        None => {
            let mut plain = std::process::Command::new(command);
            plain.args(args).envs(env).current_dir(work);
            plain.stdin(Stdio::piped()).stdout(Stdio::piped());
            goat2_engine_api::spawn_guard::spawn_locked(|| plain.spawn()).unwrap()
        }
    };
    let mut input = child.stdin.take().unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    let (tx, answers) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in output.lines().map_while(Result::ok) {
            let _ = tx.send(serde_json::from_str(&line).unwrap());
        }
    });
    let mut answer = |id: u64, method: &str, params: Value| {
        let call = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(input, "{call}").unwrap();
        loop {
            let said = answers.recv_timeout(Duration::from_secs(30)).unwrap();
            if said["id"] == json!(id) {
                return said["result"].clone();
            }
        }
    };
    let client = json!({"name": "test", "version": "1"});
    let hello = json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": client});
    answer(1, "initialize", hello);
    assert_eq!(
        answer(2, "tools/list", json!({}))["tools"][0]["name"],
        "look"
    );
    let said = answer(3, "tools/call", json!({"name": "look", "arguments": {}}));
    drop(input);
    child.wait().unwrap();
    said["content"][0]["text"]
        .as_str()
        .unwrap()
        .trim()
        .to_owned()
}

fn copy(from: &Path, to: &Path) {
    goat2_engine_api::spawn_guard::create_locked(|| std::fs::copy(from, to).unwrap());
}

/// The real policy, launcher and bridge program.
#[test]
#[ignore = "starts real programs: run cargo build -p goat2-sandbox -p goat2-acp-mcp-bridge first"]
fn a_server_behind_the_fence_answers_and_reads_no_other_sessions_folder() {
    let dir = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
    let (install, data) = (home.join("apps/goat/versions/1"), home.join(".goat2"));
    let work = home.join("work");
    for folder in [
        &install,
        &work,
        &data.join("threads/t1"),
        &data.join("threads/t2"),
    ] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let built = std::env::current_exe().unwrap();
    let built = built.ancestors().nth(2).unwrap();
    for program in ["goat2-sandbox-exec", "goat2-acp-mcp-bridge"] {
        copy(&built.join(program), &install.join(program));
    }
    std::fs::write(install.join("goat2-host"), "host").unwrap();
    let bridge = install.join("goat2-acp-mcp-bridge");
    TEST_BRIDGE.lock().unwrap().insert(data.clone(), bridge);
    let script = work.join("notes");
    std::fs::write(&script, SERVER).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    let fence = VaultFence::new(FenceConfig {
        data_dir: data.clone(),
        env: HostEnv {
            home: Some(home.clone()),
            ..HostEnv::default()
        },
        host_program: Some(install.join("goat2-host")),
        probe: Arc::new(probe_machine),
        compile: Arc::new(compile_profile),
        chosen: Arc::new(Default::default),
        running: Running::new(),
    });
    let start = |thread: &str| {
        let answer = fence.for_session(&SessionInput {
            thread,
            mode: &RuntimeModeKnown::FullAccess.into(),
            support: VaultFenceSupport::Supported,
            program: None,
            arguments: &[],
            provider_homes: &[],
            workspaces: std::slice::from_ref(&work),
            delivered: &[],
        });
        let running = answer.state(1).unwrap();
        match answer {
            SessionFence::Request { request, .. } => (request, running),
            other => panic!("{other:?}"),
        }
    };
    let (request, running) = start("t1");
    let (_, _other) = start("t2");
    let own = mcp_cache_folder(&data, "t1").unwrap();
    let look = [
        own.join("list.json"),
        mcp_cache_folder(&data, "t2").unwrap().join("list.json"),
        data.join("cache/mcp-lazy/list.json"),
        data.join("keys/mcp-lazy.key"),
    ];
    for file in &look[..3] {
        std::fs::write(file, "canary").unwrap();
    }
    let look = look.map(|file| file.to_str().unwrap().to_owned()).join(" ");
    let run = |server: &str, fence: Option<FenceRequest>| {
        let env = BTreeMap::from([("LOOK".to_owned(), look.clone())]);
        let mut spec = spec(server, &script, env).with_vault_fence(fence);
        apply(&data, &HostSettings::default(), "codex", &mut spec);
        (
            ask(&spec, &work),
            after(launch(&spec).1, "--cache").to_path_buf(),
        )
    };
    let (seen, list) = run("sv6b-real-unfenced", None);
    assert_eq!(seen, "yes yes yes yes");
    assert!(list.is_file() && list.parent() == own.parent());
    let (seen, list) = run("sv6b-real-fenced", Some(request));
    assert_eq!(seen, "yes no no no");
    assert!(list.is_file() && list.parent() == Some(own.as_path()));

    // A session without the fence, for example of Claude. Its servers see no more than a fenced agent.
    let _installed = goat2_engine_api::vault_fence::fence_for_this_thread(Some(fence.clone()));
    let env = BTreeMap::from([("LOOK".to_owned(), look.clone())]);
    let mut open = spec("sv6b-real-open", &script, env);
    open.engine.cwd = work.to_str().unwrap().into();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let held = runtime.block_on(fence_servers(&mut open, &work)).unwrap();
    assert!(held.is_some() && has_fenced_servers("t1"));
    apply(&data, &HostSettings::default(), "claudeAgent", &mut open);
    assert_eq!(ask(&open, &work), "no no no no");
    // The provider may start them again.
    assert_eq!(ask(&open, &work), "no no no no");
    drop(held);
    assert!(!has_fenced_servers("t1"));

    let until = Instant::now() + Duration::from_secs(10);
    while events_of("sv6b-real-fenced").is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20)); // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
    }
    assert_eq!(
        events_of("sv6b-real-fenced"),
        [json!("resources_list_changed")]
    );
    drop(running);
    assert!(!own.exists());
}
