//! Prompt budget (R1-L2): the bytes every GOAT agent session pays before its first message.
//!
//! Renders a fixed set of session profiles through [compose_session_instructions] plus the MCP
//! tool listing GOAT always sends (`goat_describe`, `goat_call`, `goat_screen_run`, `goat_run`:
//! name, description and input schema from the catalog) and pins their byte counts in
//! `prompt_budget.json` next to this file. `pnpm check:ratchets` reads that file
//! (`prompt-budget` in `scripts/ratchets.json`), so a PR that makes the prompt bigger must
//! raise the ceiling in review. Refresh the file with
//! `PROMPT_BUDGET_WRITE=1 cargo test -p goat2-host-core --lib prompt_budget`.
//!
//! Profiles stay independent of the machine: skill files sit outside any home folder, and the
//! OS-specific `<computer_use>` core is measured once at its longest OS variant.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;

const SNAPSHOT: &str = include_str!("prompt_budget.json");
const SNAPSHOT_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/core/prompt_budget.json");

fn skill(name: &str) -> Option<PathBuf> {
    Some(PathBuf::from(format!(
        "/opt/goat2-data/builtin-skills/{name}/SKILL.md"
    )))
}

fn full_ctx(harness: &str) -> SessionInstructionsContext {
    SessionInstructionsContext {
        has_goat_tools: true,
        is_bot: false,
        harness: harness.into(),
        model: Some("model-x".into()),
        model_name: None,
        reasoning_effort: Some("high".into()),
        native_subagents: true,
        screen_code: true,
        screen_code_skill_path: skill("screen-code"),
        browser: true,
        browser_skill_path: skill("browser"),
        computer_use: false,
        computer_use_skill_path: None,
        // phone-use is active whenever screen-code is (build_session_skills).
        phone_use: true,
        phone_use_skill_path: skill("phone-use"),
        code_mode_listed: false,
        code_mode_skill_path: None,
        // The <artifacts> section (artifact store open) has its own cap, ARTIFACTS_SECTION_MAX_BYTES.
        artifacts: false,
        artifacts_skill_path: None,
        images: None,
        memory_block: None,
        worktree_block: None,
        channel_tools: None,
        final_confirm: false,
    }
}

/// The measured session profiles, by name.
pub(super) fn profiles() -> Vec<(&'static str, SessionInstructionsContext)> {
    vec![
        (
            "minimal",
            SessionInstructionsContext {
                harness: "Codex".into(),
                ..Default::default()
            },
        ),
        ("codex", full_ctx("Codex")),
        (
            "claude-code-mode",
            SessionInstructionsContext {
                native_subagents: false,
                code_mode_listed: true,
                code_mode_skill_path: skill("code-mode"),
                ..full_ctx("Claude Code")
            },
        ),
        // The longest image rules: a ready route and the Antigravity preference.
        (
            "antigravity",
            SessionInstructionsContext {
                images: Some(ImageTools {
                    routes: vec![("openai".into(), "gpt-image-2.6-sunburst".into())],
                    transparent: true,
                    edits: true,
                }),
                ..full_ctx("Antigravity")
            },
        ),
        (
            "bot",
            SessionInstructionsContext {
                is_bot: true,
                native_subagents: false,
                ..full_ctx("Codex")
            },
        ),
    ]
}

/// MCP tools GOAT lists to every engine: what the engine puts in the model's tool list.
pub(super) fn listed_tool_bytes() -> Vec<(String, usize)> {
    goat2_host_mcp_catalog::registry()
        .iter()
        .filter(|e| matches!(e["listing"].as_str(), Some("core" | "screen" | "code_mode")))
        .map(|e| {
            let tool = json!({"name": e["name"], "description": e["description"], "inputSchema": e["inputSchema"]});
            (
                e["name"].as_str().unwrap_or_default().to_owned(),
                tool.to_string().len(),
            )
        })
        .collect()
}

fn longest_computer_use_core() -> usize {
    crate::skills::builtin::HostOsProfile::ALL
        .iter()
        .map(|profile| crate::skills::builtin::computer_use_skill_core(*profile).len())
        .max()
        .unwrap_or(0)
}

/// Compact JSON with object keys sorted at every level (serde_json keeps insertion order when a
/// dependency turns on its `preserve_order` feature, so sort explicitly).
fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(object) => {
            let mut keys: Vec<&String> = object.keys().collect();
            keys.sort();
            let items: Vec<String> = keys
                .into_iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        Value::String(k.clone()),
                        canonical_json(&object[k])
                    )
                })
                .collect();
            format!("{{{}}}", items.join(","))
        }
        Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        other => other.to_string(),
    }
}

/// SHA-256 (lowercase hex) of the listed goat_screen_run / goat_run input schemas as
/// [canonical_json]. The prompt-budget ratchet test recomputes it from the checked-in
/// contract schema files with its own compaction (`listedContractSchema`), so the TypeScript and Rust
/// compactions cannot drift apart unnoticed.
fn listed_contract_schema_sha256() -> Value {
    use sha2::{Digest, Sha256};
    let mut out = serde_json::Map::new();
    for path in ["screen.run", "code.run"] {
        let entry = goat2_host_mcp_catalog::entry(path).expect("listed tool");
        let canonical = canonical_json(&entry["inputSchema"]);
        let digest = Sha256::digest(canonical.as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        out.insert(
            entry["name"].as_str().unwrap_or_default().to_owned(),
            json!(hex),
        );
    }
    Value::Object(out)
}

pub(super) fn measure() -> Value {
    let mut profiles_out = serde_json::Map::new();
    for (name, ctx) in profiles() {
        let text = compose_session_instructions(&ctx, crate::mcp::listed);
        profiles_out.insert(name.to_owned(), json!(text.len()));
    }
    let mut tools_out = serde_json::Map::new();
    for (name, bytes) in listed_tool_bytes() {
        tools_out.insert(name, json!(bytes));
    }
    json!({
        "profiles": profiles_out,
        "computerUseCoreMax": longest_computer_use_core(),
        "tools": tools_out,
        "listedContractSchemaSha256": listed_contract_schema_sha256(),
    })
}

#[test]
fn prompt_budget_snapshot_matches_rendered_prompts() {
    let measured = measure();
    if std::env::var_os("PROMPT_BUDGET_DUMP").is_some() {
        let dir = PathBuf::from(std::env::var_os("PROMPT_BUDGET_DUMP").unwrap());
        for (name, ctx) in profiles() {
            std::fs::write(
                dir.join(format!("{name}.txt")),
                compose_session_instructions(&ctx, crate::mcp::listed),
            )
            .unwrap();
        }
        let tools: Vec<Value> = goat2_host_mcp_catalog::registry()
            .iter()
            .filter(|e| matches!(e["listing"].as_str(), Some("core" | "screen" | "code_mode")))
            .map(|e| json!({"name": e["name"], "description": e["description"], "inputSchema": e["inputSchema"]}))
            .collect();
        std::fs::write(
            dir.join("tools.json"),
            serde_json::to_string_pretty(&tools).unwrap(),
        )
        .unwrap();
    }
    let rendered = format!("{}\n", serde_json::to_string_pretty(&measured).unwrap());
    if std::env::var_os("PROMPT_BUDGET_WRITE").is_some() {
        std::fs::write(SNAPSHOT_PATH, &rendered).expect("write prompt_budget.json");
        return;
    }
    assert_eq!(
        SNAPSHOT, rendered,
        "prompt_budget.json is stale: run PROMPT_BUDGET_WRITE=1 cargo test -p goat2-host-core --lib prompt_budget and raise scripts/ratchets.json prompt-budget only if the growth is intended"
    );
}

/// The prompt-budget ratchet (scripts/lib/ratchets-prompt-budget.ts) measures the generated
/// goat_screen_run / goat_run input schemas from the checked-in contract schema files; their
/// listed form must equal what the catalog lists at run time.
#[test]
fn listed_contract_schemas_match_the_checked_in_schema_files() {
    for (path, file) in [
        (
            "screen.run",
            include_str!("../../../../packages/contracts-rs/schema/ScreenRunRequest.schema.json"),
        ),
        (
            "code.run",
            include_str!("../../../../packages/contracts-rs/schema/CodeRunRequest.schema.json"),
        ),
    ] {
        let checked_in: Value = serde_json::from_str(file).expect("schema file");
        let listed = &goat2_host_mcp_catalog::entry(path).expect("listed tool")["inputSchema"];
        assert_eq!(
            listed,
            &goat2_host_mcp_catalog::listed_contract_schema(checked_in),
            "{path}: packages/contracts-rs/schema is stale; regenerate the contract schemas"
        );
    }
}
