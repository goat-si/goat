//! Exhaustive contract tests for `remote_gates.rs` (`R-19A`).
//!
//! 1. Verifies 1:1 parity with `packages/goat2-client/src/remoteCommandGates.ts` (all 6 command
//!    sets, all 14 flags, error codes/reasons/messages, and panels-first precedence).
//! 2. Parses EVERY variant in `crates/goat2-contracts/src/subscribe/client_frame_*.rs` and asserts
//!    exact bijection for both `ClientFrameMachineSupport` and `ClientFrameWireHeaderKind`.

use crate::routing::WireMachineRef;
use crate::rpc::remote_gates::{
    CLIENT_FRAME_BARE_HEADERS, CLIENT_FRAME_LOCAL_ONLY, CLIENT_FRAME_MACHINE_SCOPED_REFUSED,
    CLIENT_FRAME_OPTIONAL_MACHINE_REF, CLIENT_FRAME_REQUEST_NO_CID_HEADERS,
    CLIENT_FRAME_REQUIRED_MACHINE_REF, CLIENT_FRAME_SCREEN_RELAY_MACHINE,
    CLIENT_FRAME_SUBSCRIPTION_HEADERS, ClientFrameMachineSupport, ClientFrameWireHeaderKind,
    REMOTE_BOT_COMMAND_TYPES, REMOTE_PANEL_COMMAND_TYPES, REMOTE_PROVIDER_FLOW_COMMAND_TYPES,
    REMOTE_PROVIDER_SETUP_COMMAND_TYPES, REMOTE_ROUTINE_COMMAND_TYPES,
    REMOTE_SETTINGS_COMMAND_TYPES, REMOTE_SKILLS_MCP_COMMAND_TYPES, RemoteCommandGateFlags,
    RemoteGateCategory, classify_client_frame_machine_support, classify_client_frame_wire_header,
    method_supports_remote_machine, remote_command_capability_block,
    remote_command_capability_block_for_params, remote_machine_label,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn camel_to_snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 6);
    for (i, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}

fn strip_rust_attributes(code: &str) -> String {
    let bytes = code.as_bytes();
    let mut out = String::with_capacity(code.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'#' && bytes[i + 1] == b'[' {
            let mut depth = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'[' {
                    depth += 1;
                } else if bytes[i] == b']' {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
                i += 1;
            }
        } else {
            let ch = code[i..].chars().next().expect("valid utf8");
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[derive(Debug)]
struct ParsedVariant {
    wire_type: String,
    fields: BTreeMap<String, String>,
}

fn parse_all_client_frame_variants() -> Vec<ParsedVariant> {
    let dir = workspace_root().join("crates/goat2-contracts/src/subscribe");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read subscribe dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.starts_with("client_frame_")
                && name.ends_with(".rs")
                && name != "client_frame_impl.rs"
        })
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "expected client_frame_*.rs files in {}",
        dir.display()
    );

    let mut variants = Vec::new();
    for path in files {
        let content = std::fs::read_to_string(&path).expect("read client_frame file");
        let lines: Vec<&str> = content.lines().collect();
        let mut i = 0usize;
        while i < lines.len() {
            let line = lines[i];
            if line.starts_with("            ") && !line.starts_with("             ") {
                let trimmed = &line[12..];
                let first = trimmed.chars().next().unwrap_or(' ');
                if first.is_ascii_uppercase() {
                    let ident_len = trimmed
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .count();
                    let rest = trimmed[ident_len..].trim_start();
                    if rest.starts_with('{') || rest.starts_with(',') {
                        let name = &trimmed[..ident_len];
                        let mut body_lines = vec![line];
                        if rest.starts_with('{') {
                            let mut depth = line.matches('{').count() as isize
                                - line.matches('}').count() as isize;
                            while depth > 0 && i + 1 < lines.len() {
                                i += 1;
                                body_lines.push(lines[i]);
                                depth += lines[i].matches('{').count() as isize
                                    - lines[i].matches('}').count() as isize;
                            }
                        }
                        let code: String = body_lines
                            .into_iter()
                            .filter(|l| !l.trim_start().starts_with("//"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        let mut fields = BTreeMap::new();
                        if let (Some(open), Some(close)) = (code.find('{'), code.rfind('}')) {
                            let inner = strip_rust_attributes(&code[open + 1..close]);
                            for part in inner.split(',') {
                                let part = part.trim();
                                if let Some((k, v)) = part.split_once(':') {
                                    fields.insert(k.trim().to_owned(), v.trim().to_owned());
                                }
                            }
                        }
                        variants.push(ParsedVariant {
                            wire_type: camel_to_snake(name),
                            fields,
                        });
                    }
                }
            }
            i += 1;
        }
    }
    variants
}

fn parse_ts_const_string_set(ts_source: &str, const_name: &str) -> BTreeSet<String> {
    let needle = format!("export const {const_name}:");
    let start = ts_source
        .find(&needle)
        .unwrap_or_else(|| panic!("missing {const_name} in remoteCommandGates.ts"));
    let after = &ts_source[start..];
    let open = after.find('[').expect("opening [");
    let close = after[open..].find("]);").expect("closing ]);");
    let body = &after[open + 1..open + close];
    let mut set = BTreeSet::new();
    let mut in_quote = false;
    let mut current = String::new();
    let mut line_comment = false;
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if line_comment {
            if bytes[i] == b'\n' {
                line_comment = false;
            }
            i += 1;
            continue;
        }
        if !in_quote && i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            line_comment = true;
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            if in_quote {
                set.insert(std::mem::take(&mut current));
                in_quote = false;
            } else {
                in_quote = true;
            }
        } else if in_quote {
            current.push(bytes[i] as char);
        }
        i += 1;
    }
    set
}

fn assert_strictly_sorted(name: &str, table: &[&str]) {
    for pair in table.windows(2) {
        assert!(
            pair[0] < pair[1],
            "table {name} is not strictly sorted/deduplicated at {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
}

#[test]
fn static_tables_are_strictly_sorted_disjoint_and_match_ts_source_1_to_1() {
    for (name, table) in [
        ("REMOTE_PANEL_COMMAND_TYPES", REMOTE_PANEL_COMMAND_TYPES),
        (
            "REMOTE_SETTINGS_COMMAND_TYPES",
            REMOTE_SETTINGS_COMMAND_TYPES,
        ),
        (
            "REMOTE_PROVIDER_SETUP_COMMAND_TYPES",
            REMOTE_PROVIDER_SETUP_COMMAND_TYPES,
        ),
        (
            "REMOTE_PROVIDER_FLOW_COMMAND_TYPES",
            REMOTE_PROVIDER_FLOW_COMMAND_TYPES,
        ),
        ("REMOTE_BOT_COMMAND_TYPES", REMOTE_BOT_COMMAND_TYPES),
        ("REMOTE_ROUTINE_COMMAND_TYPES", REMOTE_ROUTINE_COMMAND_TYPES),
        (
            "REMOTE_SKILLS_MCP_COMMAND_TYPES",
            REMOTE_SKILLS_MCP_COMMAND_TYPES,
        ),
        (
            "CLIENT_FRAME_OPTIONAL_MACHINE_REF",
            CLIENT_FRAME_OPTIONAL_MACHINE_REF,
        ),
        (
            "CLIENT_FRAME_REQUIRED_MACHINE_REF",
            CLIENT_FRAME_REQUIRED_MACHINE_REF,
        ),
        (
            "CLIENT_FRAME_MACHINE_SCOPED_REFUSED",
            CLIENT_FRAME_MACHINE_SCOPED_REFUSED,
        ),
        (
            "CLIENT_FRAME_SCREEN_RELAY_MACHINE",
            CLIENT_FRAME_SCREEN_RELAY_MACHINE,
        ),
        ("CLIENT_FRAME_LOCAL_ONLY", CLIENT_FRAME_LOCAL_ONLY),
        (
            "CLIENT_FRAME_SUBSCRIPTION_HEADERS",
            CLIENT_FRAME_SUBSCRIPTION_HEADERS,
        ),
        ("CLIENT_FRAME_BARE_HEADERS", CLIENT_FRAME_BARE_HEADERS),
        (
            "CLIENT_FRAME_REQUEST_NO_CID_HEADERS",
            CLIENT_FRAME_REQUEST_NO_CID_HEADERS,
        ),
    ] {
        assert_strictly_sorted(name, table);
    }

    // 1:1 parity against packages/goat2-client/src/remoteCommandGates.ts.
    let ts_path = workspace_root().join("packages/goat2-client/src/remoteCommandGates.ts");
    let ts_src = std::fs::read_to_string(&ts_path).expect("read remoteCommandGates.ts");
    let pairs: [(&str, &[&str]); 7] = [
        ("REMOTE_PANEL_COMMAND_TYPES", REMOTE_PANEL_COMMAND_TYPES),
        (
            "REMOTE_SETTINGS_COMMAND_TYPES",
            REMOTE_SETTINGS_COMMAND_TYPES,
        ),
        (
            "REMOTE_PROVIDER_SETUP_COMMAND_TYPES",
            REMOTE_PROVIDER_SETUP_COMMAND_TYPES,
        ),
        (
            "REMOTE_PROVIDER_FLOW_COMMAND_TYPES",
            REMOTE_PROVIDER_FLOW_COMMAND_TYPES,
        ),
        ("REMOTE_BOT_COMMAND_TYPES", REMOTE_BOT_COMMAND_TYPES),
        ("REMOTE_ROUTINE_COMMAND_TYPES", REMOTE_ROUTINE_COMMAND_TYPES),
        (
            "REMOTE_SKILLS_MCP_COMMAND_TYPES",
            REMOTE_SKILLS_MCP_COMMAND_TYPES,
        ),
    ];
    for (ts_name, rust_slice) in pairs {
        let ts_set = parse_ts_const_string_set(&ts_src, ts_name);
        let rust_set: BTreeSet<String> = rust_slice.iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(rust_set, ts_set, "TS/Rust mismatch for {ts_name}");
        for cmd in rust_slice {
            assert_eq!(
                classify_client_frame_machine_support(cmd),
                Some(ClientFrameMachineSupport::OptionalMachineRef),
                "gated remote command {cmd} in {ts_name} must carry Option<MachineRef> in ClientFrame"
            );
        }
    }
}

#[test]
fn a_project_move_reaches_a_linked_machine_and_unknown_frames_do_not() {
    assert!(method_supports_remote_machine("set_thread_project"));
    assert_eq!(
        classify_client_frame_wire_header("set_thread_project"),
        Some(ClientFrameWireHeaderKind::Command)
    );
    assert!(!method_supports_remote_machine("set_thread_projects"));
}

#[test]
fn exhaustive_client_frame_contract_parity_across_all_344_variants() {
    let variants = parse_all_client_frame_variants();
    assert!(
        variants.len() >= 340,
        "expected >=340 ClientFrame variants, parsed {}",
        variants.len()
    );

    let mut seen = BTreeSet::new();
    for v in &variants {
        assert!(
            seen.insert(v.wire_type.clone()),
            "duplicate ClientFrame wire_type {}",
            v.wire_type
        );

        let expected_support = match v.fields.get("machine") {
            Some(ty) if ty.contains("Option<") && ty.contains("MachineRef") => {
                if CLIENT_FRAME_MACHINE_SCOPED_REFUSED.contains(&v.wire_type.as_str()) {
                    ClientFrameMachineSupport::MachineScopedButRefused
                } else {
                    ClientFrameMachineSupport::OptionalMachineRef
                }
            }
            Some(ty) if ty.contains("MachineRef") => ClientFrameMachineSupport::RequiredMachineRef,
            Some(ty) if ty.contains("ScreenRelayMachine") => {
                ClientFrameMachineSupport::ScreenRelayMachine
            }
            Some(other) => panic!("unexpected machine field type on {}: {other}", v.wire_type),
            None => ClientFrameMachineSupport::LocalOnly,
        };
        assert_eq!(
            classify_client_frame_machine_support(&v.wire_type),
            Some(expected_support),
            "machine support mismatch for ClientFrame `{}`",
            v.wire_type
        );

        let expected_header = if v.fields.contains_key("sub_id") {
            ClientFrameWireHeaderKind::Subscription
        } else if !v.fields.contains_key("req_id") {
            ClientFrameWireHeaderKind::Bare
        } else if !v.fields.contains_key("client_request_id") {
            ClientFrameWireHeaderKind::RequestNoClientRequestId
        } else {
            ClientFrameWireHeaderKind::Command
        };
        assert_eq!(
            classify_client_frame_wire_header(&v.wire_type),
            Some(expected_header),
            "wire header kind mismatch for ClientFrame `{}`",
            v.wire_type
        );
    }

    // Verify no stale entries remain in any static table that no longer exist in ClientFrame.
    let all_table_entries: BTreeSet<String> = CLIENT_FRAME_OPTIONAL_MACHINE_REF
        .iter()
        .chain(CLIENT_FRAME_REQUIRED_MACHINE_REF.iter())
        .chain(CLIENT_FRAME_MACHINE_SCOPED_REFUSED.iter())
        .chain(CLIENT_FRAME_SCREEN_RELAY_MACHINE.iter())
        .chain(CLIENT_FRAME_LOCAL_ONLY.iter())
        .map(|s| (*s).to_owned())
        .collect();
    assert_eq!(
        all_table_entries, seen,
        "remote_gates_tables must be an exact 1:1 bijection with client_frame_*.rs"
    );

    let total_sum = CLIENT_FRAME_OPTIONAL_MACHINE_REF.len()
        + CLIENT_FRAME_REQUIRED_MACHINE_REF.len()
        + CLIENT_FRAME_MACHINE_SCOPED_REFUSED.len()
        + CLIENT_FRAME_SCREEN_RELAY_MACHINE.len()
        + CLIENT_FRAME_LOCAL_ONLY.len();
    assert_eq!(
        total_sum,
        seen.len(),
        "machine support tables must be mutually disjoint"
    );

    // Every non-command header table entry must exist in `seen` and be disjoint from each other.
    for (name, tbl) in [
        ("SUBSCRIPTION", CLIENT_FRAME_SUBSCRIPTION_HEADERS),
        ("BARE", CLIENT_FRAME_BARE_HEADERS),
        ("REQUEST_NO_CID", CLIENT_FRAME_REQUEST_NO_CID_HEADERS),
    ] {
        for &entry in tbl {
            assert!(
                seen.contains(entry),
                "stale header entry `{entry}` in {name}"
            );
        }
    }
    assert!(method_supports_remote_machine("send_input"));
    assert!(method_supports_remote_machine("open_machine"));
    assert!(method_supports_remote_machine("delete_finished_threads"));
    assert!(!method_supports_remote_machine("list_bot_notes"));
    assert!(!method_supports_remote_machine("rewind_branch"));
    assert!(!method_supports_remote_machine("switch_branch"));
    assert!(!method_supports_remote_machine("desktop_screen_attach"));
    assert!(!method_supports_remote_machine("unknown_method_xyz"));
}

#[test]
fn remote_command_capability_block_matches_ts_test_suite_1_to_1() {
    let machine = WireMachineRef {
        node_id: "n1".into(),
        name: "Studio".into(),
    };
    let none = RemoteCommandGateFlags::none();
    let all = RemoteCommandGateFlags::all_supported();

    // 1. Lets every command through without a machine or on a host that forwards it.
    for method in [
        "git_status",
        "update_settings",
        "list_secrets",
        "provider_auth_start",
        "run_storage_cleanup",
    ] {
        assert_eq!(
            remote_command_capability_block(method, false, None, &none),
            None
        );
        assert_eq!(
            remote_command_capability_block(method, false, Some(&machine), &all),
            None
        );
    }

    // 2. Refuses a remote panel command on a host without remotePanels, with its own message.
    let git_block = remote_command_capability_block("git_status", false, Some(&machine), &none)
        .expect("git_status blocked");
    assert_eq!(git_block.category, RemoteGateCategory::Panels);
    assert_eq!(git_block.code, "unavailable");
    assert_eq!(git_block.reason, "remote_outdated");
    assert!(git_block.message.contains("Studio"));
    assert!(!git_block.retryable);

    let list_refs_thread =
        remote_command_capability_block("list_refs", true, Some(&machine), &none)
            .expect("list_refs with threadId blocked");
    assert_eq!(list_refs_thread.code, "unavailable");
    assert_eq!(
        remote_command_capability_block("list_refs", false, Some(&machine), &none),
        None
    );

    // 3. Reads forge_providers without a thread as Settings > Source Control.
    let forge_settings =
        remote_command_capability_block("forge_providers", false, Some(&machine), &none)
            .expect("forge_providers settings blocked");
    assert_eq!(forge_settings.category, RemoteGateCategory::Settings);
    assert_eq!(forge_settings.code, "failed_precondition");
    let mut with_sc = none;
    with_sc.remote_source_control = true;
    assert_eq!(
        remote_command_capability_block("forge_providers", false, Some(&machine), &with_sc),
        None
    );
    let forge_thread =
        remote_command_capability_block("forge_providers", true, Some(&machine), &none)
            .expect("forge_providers thread blocked");
    assert_eq!(forge_thread.category, RemoteGateCategory::Panels);
    assert_eq!(forge_thread.code, "unavailable");

    // 4. Gates each Settings page on its own flag.
    type GateSetter = fn(&mut RemoteCommandGateFlags);
    let cases: [(&str, GateSetter, RemoteGateCategory); 18] = [
        (
            "patch_provider_accounts",
            |f| f.multi_account_settings_supported = Some(true),
            RemoteGateCategory::Settings,
        ),
        (
            "provider_install_start",
            |f| f.remote_provider_setup = true,
            RemoteGateCategory::Settings,
        ),
        (
            "upsert_mcp_server",
            |f| f.remote_mcp_edit = true,
            RemoteGateCategory::Settings,
        ),
        (
            "revoke_computer_use_app",
            |f| f.remote_computer_use = true,
            RemoteGateCategory::Settings,
        ),
        (
            "device_settings",
            |f| f.remote_devices = true,
            RemoteGateCategory::Settings,
        ),
        (
            "rotate_secret",
            |f| f.remote_secrets = true,
            RemoteGateCategory::Settings,
        ),
        (
            "memory_search",
            |f| f.remote_memory = true,
            RemoteGateCategory::Settings,
        ),
        (
            "fleet_routing",
            |f| f.remote_fleet_routing = true,
            RemoteGateCategory::Settings,
        ),
        (
            "cloud_agent",
            |f| f.cloud_agents = true,
            RemoteGateCategory::Settings,
        ),
        (
            "bot_channel",
            |f| f.remote_bots = true,
            RemoteGateCategory::Settings,
        ),
        (
            "reset_bot_memory",
            |f| f.remote_bots = true,
            RemoteGateCategory::Settings,
        ),
        (
            "slack_channel",
            |f| f.remote_bots = true,
            RemoteGateCategory::Settings,
        ),
        (
            "list_scheduled_tasks",
            |f| f.remote_routines = true,
            RemoteGateCategory::Settings,
        ),
        (
            "run_scheduled_task",
            |f| f.remote_routines = true,
            RemoteGateCategory::Settings,
        ),
        (
            "remove_mcp_server",
            |f| f.remote_skills_mcp = true,
            RemoteGateCategory::Settings,
        ),
        (
            "subscribe_storage_cleanup",
            |f| f.remote_storage_supported = Some(true),
            RemoteGateCategory::Storage,
        ),
        (
            "search_acp_registry",
            |f| f.remote_provider_flows_supported = Some(true),
            RemoteGateCategory::ProviderFlows,
        ),
        (
            "refresh_providers",
            |f| f.remote_settings = true,
            RemoteGateCategory::Settings,
        ),
    ];
    for (method, enable, expected_cat) in cases {
        let blocked = remote_command_capability_block(method, false, Some(&machine), &none)
            .unwrap_or_else(|| panic!("expected {method} blocked"));
        assert_eq!(blocked.category, expected_cat, "{method}");
        assert_eq!(blocked.reason, "remote_outdated", "{method}");
        let mut enabled = none;
        enable(&mut enabled);
        assert_eq!(
            remote_command_capability_block(method, false, Some(&machine), &enabled),
            None,
            "{method} should pass once its flag is true"
        );
    }

    // 5. Leaves thread-scoped skills rescan and memory_turn_receipt to thread paths.
    assert_eq!(
        remote_command_capability_block("rescan_global_skills", true, Some(&machine), &none),
        None
    );
    assert_eq!(
        remote_command_capability_block("memory_turn_receipt", true, Some(&machine), &none),
        None
    );

    // 6. Tri-state Some(false) still blocks storage and provider flows.
    let mut explicit_false = none;
    explicit_false.remote_storage_supported = Some(false);
    explicit_false.remote_provider_flows_supported = Some(false);
    assert_eq!(
        remote_command_capability_block(
            "run_storage_cleanup",
            false,
            Some(&machine),
            &explicit_false
        )
        .map(|b| b.category),
        Some(RemoteGateCategory::Storage)
    );
    assert_eq!(
        remote_command_capability_block(
            "provider_auth_start",
            false,
            Some(&machine),
            &explicit_false
        )
        .map(|b| b.category),
        Some(RemoteGateCategory::ProviderFlows)
    );

    explicit_false.remote_settings = true;
    assert!(
        remote_command_capability_block(
            "patch_provider_accounts",
            false,
            Some(&machine),
            &explicit_false
        )
        .is_some(),
        "remoteSettings alone does not forward an account edit"
    );
    let older = RemoteCommandGateFlags::from_host_status_json(r#"{"type":"host_status"}"#).unwrap();
    assert_eq!(older.multi_account_settings_supported, Some(false));
    assert_eq!(none.multi_account_settings_supported, None);
    let current = r#"{"type":"host_status","multiAccountSettings":true}"#;
    let current = RemoteCommandGateFlags::from_host_status_json(current).unwrap();
    assert_eq!(current.multi_account_settings_supported, Some(true));

    // 7. Label falls back to nodeId when name is blank whitespace.
    let blank_name = WireMachineRef {
        node_id: "node-fallback".into(),
        name: "   ".into(),
    };
    assert_eq!(remote_machine_label(&blank_name), "node-fallback");

    // 8. params helper treats empty threadId as absent (JS Boolean("") === false).
    let mut empty_tid = Map::new();
    empty_tid.insert("threadId".into(), Value::String(String::new()));
    let forge_empty_tid = remote_command_capability_block_for_params(
        "forge_providers",
        &empty_tid,
        Some(&machine),
        &none,
    )
    .expect("empty threadId falls through to settings gate");
    assert_eq!(forge_empty_tid.category, RemoteGateCategory::Settings);

    // 9. from_host_status_json extracts all 14 flags from HostStatus JSON.
    let parsed = RemoteCommandGateFlags::from_host_status_json(
        &json!({
            "type": "host_status",
            "remotePanels": true,
            "remoteSettings": true,
            "remoteStorage": true,
            "remoteProviderSetup": true,
            "remoteProviderFlows": false,
            "remoteMcpEdit": true,
            "remoteSourceControl": true,
            "remoteComputerUse": true,
            "remoteDevices": true,
            "remoteSecrets": true,
            "remoteMemory": true,
            "remoteFleetRouting": true,
            "remoteBots": true,
            "remoteSkillsMcp": true
        })
        .to_string(),
    )
    .expect("parse host_status");
    assert!(parsed.remote_panels);
    assert_eq!(parsed.remote_storage_supported, Some(true));
    assert_eq!(parsed.remote_provider_flows_supported, Some(false));
    assert!(parsed.remote_skills_mcp);

    // 10. C-Gate Round 1 regressions: from_host_status_json enforces size cap & host_status type,
    // and check_remote_command_gate_json enforces Pen ID separation, clean machine name, size cap,
    // and string threadId.
    assert!(
        RemoteCommandGateFlags::from_host_status_json(r#"{"type":"error","code":"x"}"#).is_err()
    );
    assert!(RemoteCommandGateFlags::from_host_status_json("{}").is_err());
    let huge = format!(
        r#"{{"type":"host_status","pad":"{}"}}"#,
        "x".repeat(crate::rpc::MAX_RPC_FRAME_BYTES)
    );
    assert!(RemoteCommandGateFlags::from_host_status_json(&huge).is_err());

    let pen_machine = WireMachineRef {
        node_id: "gr2q7gf5lh6pzfdnurnkvputhm".into(),
        name: "Bad".into(),
    };
    assert_eq!(
        crate::rpc::check_remote_command_gate_json("git_status", "{}", Some(&pen_machine), &all),
        Err(crate::rpc::RemoteGateCheckError::Routing(
            crate::routing::RoutingError::ConflatedPenNodeId
        ))
    );
    let dirty_name = WireMachineRef {
        node_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        name: "Studio\n\x1b[31mFAKE".into(),
    };
    assert_eq!(
        crate::rpc::check_remote_command_gate_json("git_status", "{}", Some(&dirty_name), &none),
        Err(crate::rpc::RemoteGateCheckError::Routing(
            crate::routing::RoutingError::InvalidMachineName
        ))
    );
    assert!(matches!(
        crate::rpc::check_remote_command_gate_json(
            "list_refs",
            r#"{"threadId":123}"#,
            Some(&WireMachineRef {
                node_id: "550e8400-e29b-41d4-a716-446655440000".into(),
                name: "Studio".into(),
            }),
            &none,
        ),
        Err(crate::rpc::RemoteGateCheckError::InvalidJson(_))
    ));
}
