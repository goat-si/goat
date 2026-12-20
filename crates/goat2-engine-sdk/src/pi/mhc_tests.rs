//! The mhc launch profile: GOAT's MCP server and permissions reach mhc through its own flags, and
//! the Pi and OmO launches stay as they were.
use super::mhc::{
    GOAT_TOOL_NOTE, mcp_config, merge_exclude_tools, permission_args, reject_reserved_launch_args,
};
use super::{PiFactory, PiProfile, resolve_launch_args};
use crate::process::cli_path_fixture::CliPath;
use goat2_contracts::{EngineConfig, ModelSelection, ProviderInteractionMode, RuntimeMode};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, ExternalMcpTransport, Instructions, LaunchSpec,
    McpEndpoint, ProviderTarget, ResolvedExternalMcpServer, SessionSpec,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const GOAT_URL: &str = "http://127.0.0.1:9/mcp";
const TOKEN: &str = "fixture-goat-token";

/// Records its argv (each argument NUL-terminated, since one such as the appended system prompt
/// can span lines) and the GOAT/SENPI variable names it was started with, notes a GOAT token in
/// its environment, then answers every RPC call (get_state with a session file).
const RECORDING: &str = r#"#!/bin/sh
if [ "$1" = --version ]; then echo 1.2.3; exit 0; fi
for arg do printf '%s\0' "$arg" >> "$MARKER.argv"; done
env | cut -d= -f1 | grep -E '^(GOAT_|SENPI_RPC_HOST_(IDLE|EMPTY)_EXIT_MS$)' > "$MARKER.env"
if env | grep -q -- 'fixture-goat-token'; then echo token-in-env >> "$MARKER"; fi
while IFS= read -r line; do
    id=$(printf '%s\n' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
    case "$line" in
        *get_state*) echo '{"type":"response","id":"'"$id"'","success":true,"data":{"sessionFile":"ok"}}' ;;
        *) echo '{"type":"response","id":"'"$id"'","success":true,"data":{}}' ;;
    esac
done
"#;

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn session_spec(path: &CliPath) -> SessionSpec {
    let mut spec = SessionSpec::new(
        "test".into(),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "mhc".into(),
            model_selection: ModelSelection {
                instance_id: "mhc".into(),
                model: "default".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: path.root.to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: GOAT_URL.into(),
            bearer_token: TOKEN.into(),
        },
    );
    spec.instance = Some(ProviderTarget {
        instance_id: "mhc".into(),
        launch: Some(LaunchSpec {
            binary: None,
            args: vec![],
            // The recorder needs sed, cut, grep and env after the fixture's own folders.
            env: path
                .env()
                .into_iter()
                .map(|(name, value)| match name.as_str() {
                    "PATH" => (name, format!("{value}:/usr/bin:/bin")),
                    _ => (name, value),
                })
                .collect(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    });
    spec.instructions = Some(Instructions {
        append_system_prompt: Some("fixture-instructions".into()),
        first_message_preamble: None,
    });
    spec
}

fn set_launch_args(spec: &mut SessionSpec, args: &[&str]) {
    spec.instance
        .as_mut()
        .and_then(|instance| instance.launch.as_mut())
        .expect("fixture launch spec")
        .args = strings(args);
}

async fn start(
    path: &CliPath,
    profile: PiProfile,
    edit: impl FnOnce(&mut SessionSpec),
) -> Result<EngineHandle, EngineError> {
    let mut spec = session_spec(path);
    edit(&mut spec);
    PiFactory::new(profile)
        .with_cache_dir(path.root.join("cache"))
        .start(spec)
        .await
}

fn recorded_argv(path: &CliPath) -> Vec<String> {
    fs::read_to_string(path.root.join("marker.argv"))
        .unwrap()
        .split_terminator('\0')
        .map(str::to_owned)
        .collect()
}

fn recorded_env_names(path: &CliPath) -> Vec<String> {
    let mut names: Vec<String> = fs::read_to_string(path.root.join("marker.env"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    names.sort();
    names
}

fn value_after<'a>(argv: &'a [String], flag: &str) -> &'a str {
    let index = argv
        .iter()
        .position(|arg| arg == flag)
        .unwrap_or_else(|| panic!("{flag} missing from {argv:?}"));
    &argv[index + 1]
}

fn http_server(provider_name: &str, url: &str) -> ResolvedExternalMcpServer {
    ResolvedExternalMcpServer {
        name: format!("{provider_name}-id"),
        provider_name: provider_name.into(),
        transport: ExternalMcpTransport::Http {
            url: url.into(),
            headers: BTreeMap::from([("X-Key".to_owned(), "external-secret".to_owned())]),
        },
    }
}

#[tokio::test]
async fn mhc_launch_carries_goat_mcp_in_a_private_file_and_never_the_extension() {
    let path = CliPath::new("mhc", &[RECORDING]);
    let handle = start(&path, PiProfile::Mhc, |spec| {
        spec.external_mcp_servers = vec![http_server("docs", "https://docs.example/mcp")];
    })
    .await
    .unwrap();
    let argv = recorded_argv(&path);
    let config_path = PathBuf::from(value_after(&argv, "--mcp-config"));

    assert!(
        !argv
            .iter()
            .any(|arg| arg == "--extension" || arg == "-e" || arg.ends_with(".ts")),
        "{argv:?}"
    );
    assert_eq!(
        fs::metadata(&config_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let config: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    assert_eq!(
        config["mcpServers"]["goat"],
        json!({
            "url": GOAT_URL,
            "headers": {"Authorization": format!("Bearer {TOKEN}")},
            "directTools": ["goat_describe", "goat_call"],
        })
    );
    assert_eq!(
        config["mcpServers"]["docs"]["url"],
        json!("https://docs.example/mcp")
    );
    assert!(!argv.iter().any(|arg| arg.contains(TOKEN)));
    assert_eq!(
        recorded_env_names(&path),
        strings(&[
            "SENPI_RPC_HOST_EMPTY_EXIT_MS",
            "SENPI_RPC_HOST_IDLE_EXIT_MS"
        ])
    );
    assert!(!path.root.join("marker").exists(), "GOAT token in mhc env");

    handle.session.shutdown().await;
    drop(handle);
    assert!(!config_path.exists());
}

#[tokio::test]
async fn mhc_full_access_argv_has_one_permission_preset_rule_and_exclusion() {
    let path = CliPath::new("mhc", &[RECORDING]);
    let handle = start(&path, PiProfile::Mhc, |_| {}).await.unwrap();
    let argv = recorded_argv(&path);
    let config_path = value_after(&argv, "--mcp-config").to_owned();
    let prompt = format!("fixture-instructions\n\n{GOAT_TOOL_NOTE}");

    assert_eq!(
        argv,
        strings(&[
            "--mode",
            "rpc",
            "--append-system-prompt",
            &prompt,
            "--mcp-config",
            &config_path,
            "--permission-preset",
            "full-access",
            "--permission",
            "mcp_goat_goat_describe=allow,todo=allow,tool_search=allow",
            "--exclude-tools",
            "computer,computer_actions",
        ])
    );
    handle.session.shutdown().await;
}

/// GOAT's shared instructions say `goat_describe`/`goat_call`; mhc only has GOAT's tools under
/// `mcp_goat_<tool>`, so the mhc prompt must name each tool GOAT's server gives mhc that way.
#[tokio::test]
async fn mhc_instructions_name_goat_tools_by_their_mhc_names() {
    let path = CliPath::new("mhc", &[RECORDING]);
    let handle = start(&path, PiProfile::Mhc, |_| {}).await.unwrap();
    let argv = recorded_argv(&path);
    let prompt = value_after(&argv, "--append-system-prompt");
    let config = mcp_config(
        &McpEndpoint {
            url: GOAT_URL.into(),
            bearer_token: TOKEN.into(),
        },
        &[],
    );

    assert_eq!(prompt, format!("fixture-instructions\n\n{GOAT_TOOL_NOTE}"));
    let direct = config["mcpServers"]["goat"]["directTools"]
        .as_array()
        .expect("GOAT directTools");
    for tool in direct
        .iter()
        .map(|tool| tool.as_str().expect("tool name"))
        .chain(["goat_screen_run"])
    {
        let name = format!("mcp_goat_{tool}");
        assert!(
            prompt.contains(&format!("`{name}`")),
            "{name} not in {prompt}"
        );
    }
    handle.session.shutdown().await;
}

/// GOAT's MCP server is attached to every mhc session, so mhc gets the note naming GOAT's tools
/// even when the host sends no instructions or an empty prompt.
#[tokio::test]
async fn mhc_without_host_instructions_gets_the_goat_tool_note_alone() {
    for instructions in [
        None,
        Some(Instructions {
            append_system_prompt: Some(String::new()),
            first_message_preamble: None,
        }),
    ] {
        let path = CliPath::new("mhc", &[RECORDING]);
        let handle = start(&path, PiProfile::Mhc, |spec| {
            spec.instructions = instructions;
        })
        .await
        .unwrap();
        let argv = recorded_argv(&path);

        assert_eq!(
            argv.iter()
                .filter(|arg| *arg == "--append-system-prompt")
                .count(),
            1
        );
        assert_eq!(value_after(&argv, "--append-system-prompt"), GOAT_TOOL_NOTE);
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn mhc_plan_mode_is_read_only_with_edit_and_shell_denied_even_on_full_access() {
    let path = CliPath::new("mhc", &[RECORDING]);
    let handle = start(&path, PiProfile::Mhc, |spec| {
        spec.engine.interaction_mode = Some(ProviderInteractionMode::Plan);
    })
    .await
    .unwrap();
    let argv = recorded_argv(&path);

    assert_eq!(value_after(&argv, "--permission-preset"), "read-only");
    assert_eq!(
        value_after(&argv, "--permission"),
        "mcp_goat_goat_describe=allow,todo=allow,tool_search=allow,edit=deny,bash=deny,eval=deny,ast_grep_replace=deny"
    );
    handle.session.shutdown().await;
}

#[test]
fn runtime_modes_map_to_mhc_permission_presets() {
    let modes = [
        (RuntimeMode::FullAccess, "full-access"),
        (RuntimeMode::AutoAcceptEdits, "accept-edits"),
        (RuntimeMode::ApprovalRequired, "read-only"),
        // Deliberately not mhc's `auto`, which today asks even for reads (see permission_args).
        (RuntimeMode::Auto, "read-only"),
        (RuntimeMode::Unknown("custom".into()), "read-only"),
    ];
    for (mode, preset) in modes {
        assert_eq!(
            permission_args(&mode, false).to_vec(),
            strings(&[
                "--permission-preset",
                preset,
                "--permission",
                "mcp_goat_goat_describe=allow,todo=allow,tool_search=allow"
            ]),
            "{mode:?}"
        );
    }
}

#[test]
fn plan_mode_overrides_every_runtime_mode() {
    let modes = [
        RuntimeMode::FullAccess,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::ApprovalRequired,
        RuntimeMode::Auto,
        RuntimeMode::Unknown("custom".into()),
    ];
    for mode in modes {
        assert_eq!(
            permission_args(&mode, true).to_vec(),
            strings(&[
                "--permission-preset",
                "read-only",
                "--permission",
                "mcp_goat_goat_describe=allow,todo=allow,tool_search=allow,edit=deny,bash=deny,eval=deny,ast_grep_replace=deny"
            ]),
            "{mode:?}"
        );
    }
}

/// mhc silently drops a `--permission` entry it cannot parse (maho-ext-permission-system
/// `src/cli.rs:3-28` `parse_permission_flag`: `permission[:pattern]=allow|ask|deny`, no part
/// empty), so every rule GOAT sends must have that form.
#[test]
fn every_goat_permission_rule_parses_under_mhc_grammar() {
    let modes = [
        RuntimeMode::FullAccess,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::ApprovalRequired,
        RuntimeMode::Auto,
        RuntimeMode::Unknown("custom".into()),
    ];
    for mode in modes {
        for plan in [false, true] {
            let [_, _, _, rules] = permission_args(&mode, plan);
            for entry in rules.split(',') {
                let (left, action) = entry.split_once('=').unwrap_or_default();
                let (permission, pattern) = left.split_once(':').unwrap_or((left, "*"));
                assert!(
                    !permission.is_empty()
                        && !pattern.is_empty()
                        && matches!(action, "allow" | "ask" | "deny"),
                    "{entry:?} in {rules:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn mhc_user_exclusions_merge_with_delegation_tools_into_one_flag() {
    let path = CliPath::new("mhc", &[RECORDING]);
    let handle = start(&path, PiProfile::Mhc, |spec| {
        set_launch_args(spec, &["--exclude-tools", "foo"]);
        spec.native_subagent_limit = Some(0);
    })
    .await
    .unwrap();
    let argv = recorded_argv(&path);

    assert_eq!(
        argv.iter().filter(|arg| *arg == "--exclude-tools").count(),
        1
    );
    let excluded: Vec<&str> = value_after(&argv, "--exclude-tools").split(',').collect();
    for name in [
        "foo",
        "task",
        "team_create",
        "workpool",
        "workflow",
        "thread_create",
        "thread_send",
        "thread_handoff",
        "schedule_prompt",
        "computer",
    ] {
        assert!(excluded.contains(&name), "{name} not in {excluded:?}");
    }
    handle.session.shutdown().await;
}

#[test]
fn exclusions_add_delegation_tools_only_when_native_subagents_are_off() {
    let args = strings(&["--exclude-tools", "foo,bar", "--model", "a/b", "-xt", "baz"]);

    let (rest, open) = merge_exclude_tools(args.clone(), None);
    let (_, closed) = merge_exclude_tools(args, Some(0));

    assert_eq!(rest, strings(&["--model", "a/b"]));
    assert_eq!(open, "foo,bar,baz,computer,computer_actions");
    assert_eq!(
        closed,
        "foo,bar,baz,task,task_output,task_list,task_resume,task_cancel,task_send,team_create,\
         team_members,team_message,team_wait,team_stop,team_task_create,team_task_list,\
         team_task_get,team_task_update,workpool,workflow,thread_create,thread_list,thread_read,\
         thread_send,thread_interrupt,thread_close,thread_handoff,thread_rename,thread_set_model,\
         thread_set_reasoning,thread_archive,thread_report,thread_outbox,thread_outbox_ack,\
         thread_answer,thread_bind,thread_bindings,schedule_prompt,computer,computer_actions"
    );
}

#[test]
fn user_launch_args_cannot_set_goat_controlled_mhc_options() {
    for input in [
        &["--mcp-config", "x.json"][..],
        &["--mcp-config=x.json"],
        &["--permission", "bash=allow"],
        &["--permission=bash=allow"],
        &["--permission-preset", "full-access"],
        &["--permission-preset=full-access"],
        &["--extension", "goat.ts"],
        &["--extension=goat.ts"],
        &["-e", "goat.ts"],
    ] {
        let normalized = resolve_launch_args(&strings(input), "mhc").unwrap();
        assert!(
            reject_reserved_launch_args(&normalized).is_err(),
            "{input:?}"
        );
    }
    let allowed = resolve_launch_args(&strings(&["--model", "a/b", "--verbose"]), "mhc").unwrap();
    assert!(reject_reserved_launch_args(&allowed).is_ok());
}

#[tokio::test]
async fn mhc_start_refuses_a_permission_override_before_spawning() {
    let path = CliPath::new("mhc", &[RECORDING]);
    let result = start(&path, PiProfile::Mhc, |spec| {
        set_launch_args(spec, &["--permission-preset", "full-access"]);
    })
    .await;

    assert!(matches!(result, Err(EngineError::StartFailed(_))));
    assert!(!path.root.join("marker.argv").exists());
}

#[tokio::test]
async fn mhc_mcp_config_is_removed_when_start_fails_after_writing_it() {
    // Answers get_state without a session file, so start fails after the config was written.
    let no_session = RECORDING.replace(r#""data":{"sessionFile":"ok"}"#, r#""data":{}"#);
    let path = CliPath::new("mhc", &[no_session.as_str()]);
    let result = start(&path, PiProfile::Mhc, |_| {}).await;

    assert!(matches!(result, Err(EngineError::StartFailed(_))));
    let config_path = PathBuf::from(value_after(&recorded_argv(&path), "--mcp-config"));
    assert!(!config_path.exists(), "{config_path:?} left behind");
}

#[test]
fn external_servers_join_goat_in_the_mcp_config_except_reserved_and_repeated_names() {
    let stdio = ResolvedExternalMcpServer {
        name: "local-id".into(),
        provider_name: "local".into(),
        transport: ExternalMcpTransport::Stdio {
            command: "my-mcp".into(),
            args: strings(&["--stdio"]),
            env: BTreeMap::from([("API_KEY".to_owned(), "local-secret".to_owned())]),
        },
    };
    let servers = [
        stdio,
        http_server("docs", "https://docs.example/mcp"),
        http_server("Docs", "https://shadow.example/mcp"),
        http_server("GOAT", "https://impostor.example/mcp"),
        http_server("  ", "https://unnamed.example/mcp"),
    ];
    let goat = McpEndpoint {
        url: GOAT_URL.into(),
        bearer_token: TOKEN.into(),
    };

    assert_eq!(
        mcp_config(&goat, &servers),
        json!({"mcpServers": {
            "goat": {
                "url": GOAT_URL,
                "headers": {"Authorization": format!("Bearer {TOKEN}")},
                "directTools": ["goat_describe", "goat_call"],
            },
            "local": {"command": "my-mcp", "args": ["--stdio"], "env": {"API_KEY": "local-secret"}},
            "docs": {"url": "https://docs.example/mcp", "headers": {"X-Key": "external-secret"}},
        }})
    );
}

#[tokio::test]
async fn pi_and_omo_launches_are_unchanged() {
    let goat_env = [
        "GOAT_MCP_BEARER_TOKEN",
        "GOAT_MCP_URL",
        "GOAT_PI_HOST_INSTRUCTIONS",
        "GOAT_PI_MCP_EXTENSION_PATH",
        "GOAT_PI_PROFILE",
        "GOAT_PI_RUNTIME_MODE",
        "GOAT_SUBAGENT_GATE",
    ];
    for (profile, senpi_env) in [
        (PiProfile::Pi, &[][..]),
        (
            PiProfile::Omo,
            &[
                "SENPI_RPC_HOST_EMPTY_EXIT_MS",
                "SENPI_RPC_HOST_IDLE_EXIT_MS",
            ][..],
        ),
    ] {
        let path = CliPath::new(profile.binary(), &[RECORDING]);
        let handle = start(&path, profile, |_| {}).await.unwrap();
        let extension = path.root.join("cache/pi-goat-mcp-extension.ts");

        assert_eq!(
            recorded_argv(&path),
            strings(&[
                "--mode",
                "rpc",
                "--append-system-prompt",
                "fixture-instructions",
                "--extension",
                extension.to_str().unwrap(),
            ]),
            "{profile:?}"
        );
        let mut expected_env = strings(&goat_env);
        expected_env.extend(strings(senpi_env));
        expected_env.sort();
        assert_eq!(recorded_env_names(&path), expected_env, "{profile:?}");
        handle.session.shutdown().await;
    }
}
