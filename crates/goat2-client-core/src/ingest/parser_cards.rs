//! Canonical `ThreadCard` JSON payload parsing and `(node_id, raw_thread_id)` key normalization.
//!
//! Extracts direct and Hub-relayed metadata (title, owning machine `nodeId`/`name`, workspace
//! `cwd`/`root`/`worktreePath`/`branch`, and engine `providerInstanceId`/`model`/`options`/modes)
//! without ever falling back to `"Thread"`, Hub display names, or `"Pi default"`.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::indexes::{ShellCardRecord, decode_remote_machine_thread_id, js_trim};
use crate::routing::is_valid_host_environment_id;

/// Maximum `ThreadCard` JSON payload size accepted for parsing (2 MiB).
pub const MAX_CARD_PAYLOAD_BYTES: usize = 2 * 1024 * 1024;

/// Maximum number of model options retained per thread card or log line.
pub const MAX_MODEL_OPTIONS: usize = 32;

/// Internal payload marker written by `synthesize_shell_card_record` so any real direct or
/// Hub-relayed card always outranks a `read_page`-synthesized placeholder card.
pub(crate) const SYNTHETIC_HYDRATED_MARKER: &str = "_hydratedFromReadPage";

const MAX_FIELD_BYTES: usize = 4096;

/// One normalized option inside `ModelSelection.options` (e.g. `reasoningEffort = "xhigh"` or
/// `persistenceMode = true`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardModelOption {
    pub id: String,
    pub value: String,
    pub is_bool: bool,
}

/// Normalized `(node_id, raw_thread_id)` lookup key derived from raw, host-scoped (`env::tid`),
/// or remote-encoded (`goat2-remote:<enc(nodeId)>:<rawTid>`) inputs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedThreadLookupKey {
    /// Owning machine's host `nodeId` (`None` when caller did not supply or encode one).
    pub node_id: Option<String>,
    /// Bare thread ID on the owning machine.
    pub raw_thread_id: String,
    /// `true` when `node_id` was decoded from a `goat2-remote:` composite thread ID.
    pub decoded_remote: bool,
}

/// Canonical metadata extracted from a wire `ThreadCard` JSON payload.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedCardMetadata {
    pub thread_id: Option<String>,
    pub machine_node_id: Option<String>,
    pub machine_display_name: Option<String>,
    pub title: Option<String>,
    pub project_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub workspace_cwd: Option<String>,
    pub workspace_root: Option<String>,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub provider_instance_id: Option<String>,
    pub engine_driver: Option<String>,
    pub model_id: Option<String>,
    pub model_options: Vec<CardModelOption>,
    pub interaction_mode: Option<String>,
    pub runtime_mode: Option<String>,
    /// `true` when host reports auto-review active on this thread card (`autoReview`,
    /// `approvalsReviewer == "auto_review"`, or Codex `runtimeMode == "auto"`). Silent (`false`) by default.
    #[serde(default)]
    pub auto_review_active: bool,
    /// Per-thread `goat.jsonl` sequence folded into the card (`ThreadCard.appliedSeq`).
    pub applied_seq: Option<u64>,
    /// `true` when the wire card carried a forwarding `machine` origin block.
    pub has_machine_origin: bool,
    /// `true` when this payload was synthesized locally from `read_page` lines rather than
    /// received as an authoritative host `ThreadCard`.
    pub is_synthetic: bool,
}

/// Canonical metadata resolved for a `(node_id, raw_thread_id)` pair across direct and
/// Hub-relayed shell cards (real always beats synthetic, direct always beats relayed; tie-breaks
/// by `card_seq DESC`, `updated_at_ms DESC`, `transport_environment_id ASC`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedCardMetadata {
    pub node_id: String,
    pub raw_thread_id: String,
    pub title: Option<String>,
    pub machine_display_name: Option<String>,
    pub project_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub workspace_cwd: Option<String>,
    pub workspace_root: Option<String>,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub provider_instance_id: Option<String>,
    pub model_id: Option<String>,
    pub model_options: Vec<CardModelOption>,
    pub interaction_mode: Option<String>,
    pub runtime_mode: Option<String>,
    #[serde(default)]
    pub auto_review_active: bool,
    pub is_relayed: bool,
    pub is_synthetic: bool,
    pub transport_environment_id: String,
    pub applied_seq: Option<u64>,
    pub card_seq: u64,
    pub updated_at_ms: i64,
}

/// Normalizes `(node_id, thread_id)` from any client ID encoding:
/// - `goat2-remote:<encodeURIComponent(nodeId)>:<rawThreadId>` (takes precedence over any Hub
///   `node_id` mistakenly passed by the caller)
/// - `<envId>::goat2-remote:<encodeURIComponent(nodeId)>:<rawThreadId>`
/// - `<envId>::<rawThreadId>` (scoped `<envId>` takes precedence over fallback `node_id`)
/// - bare `<rawThreadId>`
///
/// Returns `None` when the resulting `raw_thread_id` is empty (including `"env::"`).
pub fn normalize_thread_lookup_key(
    node_id: Option<&str>,
    thread_id: &str,
) -> Option<NormalizedThreadLookupKey> {
    let explicit_node = clean_ident(node_id);
    let trimmed_tid = js_trim(thread_id);
    if trimmed_tid.is_empty() || trimmed_tid.len() > MAX_FIELD_BYTES {
        return None;
    }

    if let Some(remote) = decode_remote_machine_thread_id(trimmed_tid) {
        let raw = js_trim(&remote.thread_id);
        let node = clean_ident(Some(&remote.node_id));
        if raw.is_empty() {
            return None;
        }
        return Some(NormalizedThreadLookupKey {
            node_id: node.or(explicit_node),
            raw_thread_id: raw.to_owned(),
            decoded_remote: true,
        });
    }

    if let Some((prefix, suffix)) = trimmed_tid.split_once("::") {
        let trimmed_prefix = clean_ident(Some(prefix));
        let trimmed_suffix = js_trim(suffix);
        if trimmed_suffix.is_empty() {
            return None;
        }
        if let Some(remote) = decode_remote_machine_thread_id(trimmed_suffix) {
            let raw = js_trim(&remote.thread_id);
            let node = clean_ident(Some(&remote.node_id));
            if raw.is_empty() {
                return None;
            }
            return Some(NormalizedThreadLookupKey {
                node_id: node.or(trimmed_prefix).or(explicit_node),
                raw_thread_id: raw.to_owned(),
                decoded_remote: true,
            });
        }
        return Some(NormalizedThreadLookupKey {
            node_id: trimmed_prefix.or(explicit_node),
            raw_thread_id: trimmed_suffix.to_owned(),
            decoded_remote: false,
        });
    }

    Some(NormalizedThreadLookupKey {
        node_id: explicit_node,
        raw_thread_id: trimmed_tid.to_owned(),
        decoded_remote: false,
    })
}

/// Parses wire `ThreadCard` JSON bytes into [`ParsedCardMetadata`].
pub fn parse_card_metadata_bytes(payload: &[u8]) -> Option<ParsedCardMetadata> {
    if payload.is_empty() || payload.len() > MAX_CARD_PAYLOAD_BYTES {
        return None;
    }
    let value: Value = serde_json::from_slice(payload).ok()?;
    parse_card_metadata_value(&value)
}

/// Parses a wire `ThreadCard` JSON string into [`ParsedCardMetadata`].
pub fn parse_card_metadata_json(raw_json: &str) -> Option<ParsedCardMetadata> {
    parse_card_metadata_bytes(raw_json.as_bytes())
}

/// Extracts [`ParsedCardMetadata`] from a parsed wire `ThreadCard` JSON [`Value`].
pub fn parse_card_metadata_value(value: &Value) -> Option<ParsedCardMetadata> {
    let obj = value.as_object()?;
    let mut out = ParsedCardMetadata {
        applied_seq: obj
            .get("appliedSeq")
            .and_then(Value::as_u64)
            .filter(|&s| s > 0),
        is_synthetic: obj
            .get(SYNTHETIC_HYDRATED_MARKER)
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ..ParsedCardMetadata::default()
    };

    if let Some(raw_id) = clean_text(obj.get("id").and_then(Value::as_str)) {
        if let Some(remote) = decode_remote_machine_thread_id(&raw_id) {
            out.thread_id = clean_text(Some(&remote.thread_id));
            if let Some(node) = clean_ident(Some(&remote.node_id)) {
                out.machine_node_id = Some(node);
                out.has_machine_origin = true;
            }
        } else {
            out.thread_id = Some(raw_id);
        }
    }

    if let Some(machine) = obj.get("machine").and_then(Value::as_object) {
        if let Some(node_id) = clean_ident(machine.get("nodeId").and_then(Value::as_str)) {
            out.machine_node_id = Some(node_id);
            out.has_machine_origin = true;
        }
        if let Some(name) = clean_display_name(machine.get("name").and_then(Value::as_str)) {
            out.machine_display_name = Some(name);
            out.has_machine_origin = true;
        }
    }

    out.title = clean_text(obj.get("title").and_then(Value::as_str));
    out.project_id = clean_text(obj.get("projectId").and_then(Value::as_str));
    out.parent_thread_id = obj
        .get("parent")
        .and_then(Value::as_object)
        .and_then(|parent| clean_text(parent.get("threadId").and_then(Value::as_str)));

    let ws_obj = obj.get("workspace").and_then(Value::as_object);
    if let Some(workspace) = ws_obj {
        out.workspace_root = clean_text(workspace.get("root").and_then(Value::as_str));
        out.worktree_path = clean_text(workspace.get("worktreePath").and_then(Value::as_str));
        out.branch = clean_text(workspace.get("branch").and_then(Value::as_str));
    }

    let effective_cwd = clean_text(obj.get("effectiveCwd").and_then(Value::as_str));
    let mut engine_cwd = None;

    if let Some(engine) = obj.get("engine").and_then(Value::as_object) {
        engine_cwd = clean_text(engine.get("cwd").and_then(Value::as_str));
        out.provider_instance_id =
            clean_text(engine.get("providerInstanceId").and_then(Value::as_str));
        out.runtime_mode = clean_text(engine.get("runtimeMode").and_then(Value::as_str));
        out.interaction_mode = clean_text(engine.get("interactionMode").and_then(Value::as_str));
        if let Some(selection) = engine.get("modelSelection").and_then(Value::as_object) {
            if out.provider_instance_id.is_none() {
                out.provider_instance_id =
                    clean_text(selection.get("instanceId").and_then(Value::as_str));
            }
            out.model_id = clean_text(selection.get("model").and_then(Value::as_str));
            if let Some(opts) = selection.get("options") {
                out.model_options = parse_model_options_value(opts);
            }
        }
    }

    if let Some(top_mode) = clean_text(obj.get("interactionMode").and_then(Value::as_str)) {
        out.interaction_mode = Some(top_mode);
    }
    if out.runtime_mode.is_none() {
        out.runtime_mode = clean_text(
            obj.get("runtimeMode")
                .or_else(|| obj.get("runtime_mode"))
                .and_then(Value::as_str),
        );
    }
    out.engine_driver = parse_engine_ref_driver(obj);
    out.auto_review_active = parse_card_auto_review_active(obj, out.runtime_mode.as_deref(), None);

    out.workspace_cwd = resolve_effective_cwd(effective_cwd, ws_obj, engine_cwd);
    Some(out)
}

/// Extracts the canonical driver from `card.engineRef.driver` (`card.rs:157-159`).
/// Supports both plain string drivers (`"codex"`, `"pi"`, `"antigravity"`) and tagged ACP objects
/// (`{"acpRegistry": {"agentId": "..."}}`). Never inspects `providerInstanceId`.
pub fn parse_engine_ref_driver(obj: &Map<String, Value>) -> Option<String> {
    let driver = obj
        .get("engineRef")
        .and_then(Value::as_object)
        .and_then(|r| r.get("driver"))?;
    match driver {
        Value::String(s) => clean_text(Some(s.as_str())),
        Value::Object(map) => map
            .get("acpRegistry")
            .and_then(Value::as_object)
            .and_then(|acp| clean_text(acp.get("agentId").and_then(Value::as_str))),
        _ => None,
    }
}

const INSTANCE_DRIVER_PREFIXES: &[(&str, &str)] = &[
    ("claudecloud", "claudeCloud"),
    ("claude-cloud", "claudeCloud"),
    ("claude_cloud", "claudeCloud"),
    ("claudeagent", "claudeAgent"),
    ("claude-agent", "claudeAgent"),
    ("claude_agent", "claudeAgent"),
    ("claude", "claudeAgent"),
    ("codex", "codex"),
    ("antigravity", "antigravity"),
    ("aside", "aside"),
    ("grok", "grok"),
    ("devincloud", "devinCloud"),
    ("devin-cloud", "devinCloud"),
    ("devin_cloud", "devinCloud"),
    ("devin", "devinCloud"),
    ("acpregistry", "acpRegistry"),
    ("acp-registry", "acpRegistry"),
    ("acp_registry", "acpRegistry"),
    ("gemini", "gemini"),
    ("opencode", "opencode"),
    ("muse", "muse"),
    ("omo", "omo"),
    ("mhc", "mhc"),
    ("pi", "pi"),
    ("fx", "fx"),
];

const RETIRED_PROVIDER_COMPACTS: &[&str] = &[
    "cursor",
    "cursorcloud",
    "cursoragent",
    "geminicli",
    "acpregistrygemini",
];

fn is_retired_provider_slug(raw: &str) -> bool {
    let compact: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if compact.is_empty() {
        return false;
    }
    let stripped = compact.trim_end_matches(|c: char| c.is_ascii_digit());
    RETIRED_PROVIDER_COMPACTS
        .iter()
        .any(|&retired| compact == retired || stripped == retired)
}

/// Infers a built-in provider driver slug from a numbered or suffixed `providerInstanceId`
/// (e.g. `"antigravity-3"`, `"antigravity_2"`, `"antigravity3"`, `"codex-2"`, `"claude-2"`).
/// Retired providers (`cursor*`, `gemini-cli*`, `acpRegistry_gemini*`) always return `None` so
/// native clients render their generic fallback mark instead of an active vendor glyph.
/// For display/icon fallback only — never used for capability/auto-review gating.
pub fn infer_provider_driver_from_instance_id(raw: &str) -> Option<&'static str> {
    if is_retired_provider_slug(raw) {
        return None;
    }
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    for &(prefix, driver) in INSTANCE_DRIVER_PREFIXES {
        if normalized == prefix {
            return Some(driver);
        }
        if let Some(rest) = normalized.strip_prefix(prefix)
            && (rest.starts_with('-')
                || rest.starts_with('_')
                || rest.starts_with(':')
                || (!rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())))
        {
            return Some(driver);
        }
    }
    None
}

/// Infers a built-in provider driver slug from a model name when neither catalog, `engineRef.driver`,
/// nor `providerInstanceId` names one.
pub fn infer_provider_driver_from_model(model: &str) -> Option<&'static str> {
    let normalized = model.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    if normalized.starts_with("ag/") {
        return Some("antigravity");
    }
    let bare = normalized
        .strip_prefix("anthropic/")
        .or_else(|| normalized.strip_prefix("openai/"))
        .or_else(|| normalized.strip_prefix("xai/"))
        .or_else(|| normalized.strip_prefix("google/"))
        .or_else(|| normalized.strip_prefix("opencodex/"))
        .unwrap_or(&normalized);

    let matches_token = |prefix: &str| {
        bare == prefix
            || bare
                .strip_prefix(prefix)
                .is_some_and(|r| r.starts_with(['-', '_', '.', ' ']))
    };

    if [
        "gemini-4-neon",
        "gemini-4-carbon",
        "gemini-4-helium",
        "gemini-4-hydrogen",
        "gemini-4-argon",
        "orchestrator-neon",
        "orchestrator-carbon",
    ]
    .iter()
    .any(|p| matches_token(p))
    {
        return Some("antigravity");
    }
    if matches_token("claude") {
        return Some("claudeAgent");
    }
    if ["gpt", "o1", "o3", "o4", "codex"]
        .iter()
        .any(|p| matches_token(p))
    {
        return Some("codex");
    }
    if matches_token("grok") {
        return Some("grok");
    }
    None
}

/// Resolves the best display/icon provider driver for a card when a remote machine's provider
/// instance is not in the local catalog (precedence: explicit `engineRef.driver`, then
/// `providerInstanceId` prefix, then `model` inference). Retired providers (`cursor*`,
/// `gemini-cli*`, `acpRegistry_gemini*`) short-circuit to `None` so native clients never leak a
/// retired slot to an active brand glyph.
pub fn resolve_display_provider_driver(
    engine_driver: Option<&str>,
    provider_instance_id: Option<&str>,
    model_id: Option<&str>,
) -> Option<String> {
    if let Some(driver) = engine_driver.and_then(|s| clean_text(Some(s))) {
        if is_retired_provider_slug(&driver) {
            return None;
        }
        if driver.eq_ignore_ascii_case("acpRegistry")
            && provider_instance_id.is_some_and(|id| {
                is_retired_provider_slug(id)
                    || id
                        .trim()
                        .to_ascii_lowercase()
                        .trim_end_matches(|c: char| c.is_ascii_digit())
                        == "gemini"
            })
        {
            return None;
        }
        return Some(
            infer_provider_driver_from_instance_id(&driver)
                .map(str::to_owned)
                .unwrap_or(driver),
        );
    }
    if let Some(instance_id) = provider_instance_id {
        if is_retired_provider_slug(instance_id) {
            return None;
        }
        if let Some(inferred) = infer_provider_driver_from_instance_id(instance_id) {
            return Some(inferred.to_owned());
        }
    }
    model_id
        .and_then(infer_provider_driver_from_model)
        .map(str::to_owned)
}

/// Detects whether a wire `ThreadCard` reports auto-review active (silent `false` at default `full-access`).
///
/// Strict resolution priority:
/// 1. Explicit host signal (`autoReview` / `auto_review` / `approvalsReviewer == "auto_review"`).
/// 2. At `runtimeMode == "auto"`, resolved engine driver in order:
///    `resolved_driver` (from machine provider list) > `engineRef.driver`.
///    Only `"codex"` enables an auto-review subagent at `runtimeMode == "auto"`
///    (`crates/goat2-engine-codex/src/runtime.rs:32`). Unknown drivers always return `false`
///    (never substring-matched against `providerInstanceId`, never defaulted to `true`).
pub fn parse_card_auto_review_active(
    obj: &Map<String, Value>,
    runtime_mode: Option<&str>,
    resolved_driver: Option<&str>,
) -> bool {
    let explicit = obj
        .get("autoReview")
        .filter(|v| !v.is_null())
        .or_else(|| obj.get("auto_review").filter(|v| !v.is_null()))
        .or_else(|| {
            obj.get("engine").and_then(Value::as_object).and_then(|e| {
                e.get("autoReview")
                    .filter(|v| !v.is_null())
                    .or_else(|| e.get("auto_review").filter(|v| !v.is_null()))
            })
        });
    if let Some(val) = explicit {
        return match val {
            Value::Bool(b) => *b,
            Value::String(s) => matches!(
                js_trim(s).to_ascii_lowercase().as_str(),
                "true" | "active" | "enabled" | "on" | "auto_review" | "autoreview"
            ),
            Value::Object(map) => map
                .get("active")
                .or_else(|| map.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            _ => false,
        };
    }
    let reviewer = obj
        .get("approvalsReviewer")
        .or_else(|| obj.get("approvals_reviewer"))
        .or_else(|| {
            obj.get("engine").and_then(Value::as_object).and_then(|e| {
                e.get("approvalsReviewer")
                    .or_else(|| e.get("approvals_reviewer"))
            })
        })
        .and_then(Value::as_str)
        .map(js_trim);
    if let Some(r) = reviewer {
        return r.eq_ignore_ascii_case("auto_review") || r.eq_ignore_ascii_case("autoReview");
    }
    let is_auto_mode = runtime_mode
        .map(js_trim)
        .is_some_and(|mode| mode.eq_ignore_ascii_case("auto"));
    if !is_auto_mode {
        return false;
    }
    let effective_driver = clean_text(resolved_driver).or_else(|| parse_engine_ref_driver(obj));
    effective_driver.is_some_and(|driver| driver.eq_ignore_ascii_case("codex"))
}

/// Resolves effective working directory matching `goat2_contracts::ThreadCard::resolved_cwd`:
/// - `effectiveCwd` (host-populated) wins when present.
/// - For `workspace.mode == "worktree"`: returns `worktreePath` only when preparation is not
///   `"preparing"` or `"failed"`; never falls back to `workspace.root` or `engine.cwd`.
/// - For non-worktree workspaces: `worktreePath` > `workspace.root` > `engine.cwd`.
/// - Without `workspace`: `engine.cwd`.
pub(crate) fn resolve_effective_cwd(
    effective_cwd: Option<String>,
    workspace: Option<&Map<String, Value>>,
    engine_cwd: Option<String>,
) -> Option<String> {
    if effective_cwd.is_some() {
        return effective_cwd;
    }
    if let Some(ws) = workspace {
        let mode = clean_text(ws.get("mode").and_then(Value::as_str));
        let wt = clean_text(ws.get("worktreePath").and_then(Value::as_str));
        if mode.as_deref() == Some("worktree") {
            let prep = clean_text(ws.get("preparation").and_then(Value::as_str));
            if matches!(prep.as_deref(), Some("preparing" | "failed")) {
                return None;
            }
            return wt;
        }
        if wt.is_some() {
            return wt;
        }
        if let Some(root) = clean_text(ws.get("root").and_then(Value::as_str)) {
            return Some(root);
        }
    }
    engine_cwd
}

/// Parses `ModelSelection.options` (either the canonical array `[{ id, value }]` or a legacy/policy
/// object `{ id: value }`) into deduplicated, bounded [`CardModelOption`] entries.
pub fn parse_model_options_value(value: &Value) -> Vec<CardModelOption> {
    let mut out: Vec<CardModelOption> = Vec::new();
    match value {
        Value::Array(items) => {
            for item in items {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                let Some(id) = clean_text(obj.get("id").and_then(Value::as_str)) else {
                    continue;
                };
                let Some((val_str, is_bool)) = parse_option_scalar(obj.get("value")) else {
                    continue;
                };
                upsert_option(&mut out, id, val_str, is_bool);
            }
        }
        Value::Object(map) => {
            for (raw_id, raw_val) in map {
                let Some(id) = clean_text(Some(raw_id.as_str())) else {
                    continue;
                };
                let Some((val_str, is_bool)) = parse_option_scalar(Some(raw_val)) else {
                    continue;
                };
                upsert_option(&mut out, id, val_str, is_bool);
            }
        }
        _ => {}
    }
    out
}

fn upsert_option(out: &mut Vec<CardModelOption>, id: String, value: String, is_bool: bool) {
    if let Some(existing) = out.iter_mut().find(|opt| opt.id == id) {
        existing.value = value;
        existing.is_bool = is_bool;
    } else if out.len() < MAX_MODEL_OPTIONS {
        out.push(CardModelOption { id, value, is_bool });
    }
}

fn parse_option_scalar(value: Option<&Value>) -> Option<(String, bool)> {
    match value? {
        Value::String(s) => clean_text(Some(s.as_str())).map(|v| (v, false)),
        Value::Bool(b) => Some((if *b { "true" } else { "false" }.to_owned(), true)),
        _ => None,
    }
}

pub(crate) fn clean_text(raw: Option<&str>) -> Option<String> {
    let trimmed = js_trim(raw?);
    if trimmed.is_empty() || trimmed.len() > MAX_FIELD_BYTES {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

pub fn clean_display_name(raw: Option<&str>) -> Option<String> {
    let trimmed = js_trim(raw?);
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > 256
        || trimmed.chars().any(char::is_control)
        || trimmed.contains(['\u{2028}', '\u{2029}'])
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

pub(crate) fn clean_ident(raw: Option<&str>) -> Option<String> {
    let trimmed = js_trim(raw?);
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_control) {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

pub(crate) fn clean_host_node_id(raw: Option<&str>) -> Option<String> {
    let trimmed = js_trim(raw?);
    is_valid_host_environment_id(trimmed).then(|| trimmed.to_owned())
}

/// Deterministic candidate precedence: real (non-synthetic) ALWAYS beats synthetic, direct ALWAYS
/// beats relayed, then higher `card_seq`, newer `updated_at_ms`, and lexicographically smallest
/// `transport_environment_id`.
pub(crate) fn is_better_card_candidate(
    cand: &ResolvedCardMetadata,
    prev: &ResolvedCardMetadata,
) -> bool {
    (
        !cand.is_synthetic,
        !cand.is_relayed,
        cand.card_seq,
        cand.updated_at_ms,
        Reverse(cand.transport_environment_id.as_str()),
    ) > (
        !prev.is_synthetic,
        !prev.is_relayed,
        prev.card_seq,
        prev.updated_at_ms,
        Reverse(prev.transport_environment_id.as_str()),
    )
}

/// Combines an indexed [`ShellCardRecord`] and its parsed wire payload into [`ResolvedCardMetadata`].
pub(crate) fn build_resolved_card_metadata(
    card: &ShellCardRecord,
    parsed: ParsedCardMetadata,
    resolved_node: String,
    raw_tid: &str,
    machine_names: &BTreeMap<String, String>,
) -> ResolvedCardMetadata {
    let is_relayed =
        parsed.has_machine_origin || card.thread_id != raw_tid || card.machine_id != resolved_node;
    let machine_display_name = parsed.machine_display_name.or_else(|| {
        machine_names
            .get(&resolved_node)
            .and_then(|n| clean_display_name(Some(n)))
    });
    ResolvedCardMetadata {
        node_id: resolved_node,
        raw_thread_id: raw_tid.to_owned(),
        title: parsed.title.or_else(|| clean_text(Some(&card.title))),
        machine_display_name,
        project_id: parsed
            .project_id
            .or_else(|| clean_text(Some(&card.project_id))),
        parent_thread_id: parsed.parent_thread_id.or_else(|| {
            card.parent_thread_id
                .as_deref()
                .and_then(|p| clean_text(Some(p)))
        }),
        workspace_cwd: parsed.workspace_cwd,
        workspace_root: parsed.workspace_root,
        worktree_path: parsed.worktree_path,
        branch: parsed.branch,
        provider_instance_id: parsed.provider_instance_id,
        model_id: parsed.model_id,
        model_options: parsed.model_options,
        interaction_mode: parsed.interaction_mode,
        runtime_mode: parsed.runtime_mode,
        auto_review_active: parsed.auto_review_active,
        is_relayed,
        is_synthetic: parsed.is_synthetic,
        transport_environment_id: card.machine_id.clone(),
        applied_seq: parsed.applied_seq,
        card_seq: card.card_seq,
        updated_at_ms: card.updated_at_ms,
    }
}

/// Decoded fallback execution fields from `run.accepted.actualExecution`.
pub(crate) struct FallbackExecution {
    pub(crate) machine_node_id: Option<String>,
    pub(crate) provider_instance_id: Option<String>,
    pub(crate) model_id: Option<String>,
    pub(crate) model_options: Vec<CardModelOption>,
}

/// Decodes `goat2_contracts::model_policy::ActualExecution`:
/// - `machine`, `provider`, `model`: `ExecutionText` (`{"status":"confirmed","value":"..."}` | `{"status":"unknown"}`)
/// - `options`: `ExecutionOptions` (`{"status":"confirmed","value":[...]}` | `{"status":"unknown"}`)
/// - `fallbackReason.defaultSelection`: preferred over `requested` when present so a transient
///   one-reply override (`reply_override` / `fast_route` / `approved_fallback`) never overwrites
///   the thread's own model selection.
pub(crate) fn extract_actual_execution(line: &Map<String, Value>) -> Option<FallbackExecution> {
    let exec = line.get("actualExecution")?.as_object()?;
    let machine_node_id =
        clean_host_node_id(extract_execution_text(exec.get("machine")).as_deref());

    let default_sel = exec
        .get("fallbackReason")
        .and_then(Value::as_object)
        .and_then(|fb| fb.get("defaultSelection"))
        .and_then(Value::as_object);
    let requested = exec.get("requested").and_then(Value::as_object);
    let primary_sel = default_sel.or(requested);

    let confirmed_provider = extract_execution_text(exec.get("provider"));
    let confirmed_model = extract_execution_text(exec.get("model"));
    let confirmed_options = extract_execution_options(exec.get("options"));

    let provider_instance_id = primary_sel
        .and_then(|s| clean_text(s.get("instanceId").and_then(Value::as_str)))
        .or(confirmed_provider);
    let model_id = primary_sel
        .and_then(|s| clean_text(s.get("model").and_then(Value::as_str)))
        .or(confirmed_model);
    let model_options = if let Some(sel) = primary_sel {
        sel.get("options")
            .map(parse_model_options_value)
            .unwrap_or_default()
    } else {
        confirmed_options
    };

    Some(FallbackExecution {
        machine_node_id,
        provider_instance_id,
        model_id,
        model_options,
    })
}

fn extract_execution_text(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::Object(obj) => {
            if obj.get("status").and_then(Value::as_str) == Some("confirmed") {
                clean_text(obj.get("value").and_then(Value::as_str))
            } else {
                None
            }
        }
        Value::String(s) => clean_text(Some(s.as_str())),
        _ => None,
    }
}

fn extract_execution_options(val: Option<&Value>) -> Vec<CardModelOption> {
    match val {
        Some(Value::Object(obj)) => {
            if obj.get("status").and_then(Value::as_str) == Some("confirmed") {
                obj.get("value")
                    .map(parse_model_options_value)
                    .unwrap_or_default()
            } else {
                Vec::new()
            }
        }
        Some(other) => parse_model_options_value(other),
        None => Vec::new(),
    }
}
