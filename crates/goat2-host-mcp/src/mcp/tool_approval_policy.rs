//! Fail-closed `readOnlyHint` Write-MCP `"Always allow"` Block Gate, Folder-Scoped
//! Revocation, and Unoverridable Safety Classifier Ceiling (PRD Part 2 §4).
//!
//! Security invariants:
//! 1. **Unoverridable Policy Ceiling (`mcp_write_tools_always_allow`, strict default `false`)**:
//!    When `false`, any external MCP tool whose metadata does NOT carry
//!    `annotations.readOnlyHint == Some(true)` (missing, `false`, or `destructiveHint == Some(true)`)
//!    is ineligible for `"Always allow"` auto-approval AND any previously persisted `"Always allow"`
//!    grant is ignored at runtime so explicit approval is still required.
//! 2. **Folder-Scoped Approval Key & Revocation**:
//!    Every persistent grant is keyed by the canonical 3-tuple
//!    `(server_id, tool_name, canonical_workspace_root)` (resolved via `realpath` / canonicalize
//!    to block symlink bypasses) and optionally bound to the server configuration and tool schema
//!    fingerprints so server replacement or silent schema rug-pulls fail closed. No global wildcard
//!    grants exist across unrelated folders.
//! 3. **Safety Classifier Ceiling**:
//!    If the host safety classifier returns `Block`, a `PreToolUse` hook returning `Allow` MUST
//!    NEVER override the block.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::api::{ErrorCode, SurfaceError, SurfaceResult};

/// Canonical error reason when `"Always allow"` is blocked for a non-read-only external MCP tool.
pub const ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED: &str = "write_mcp_always_allow_blocked";

/// Canonical error reason when a grant scope (folder, server_id, or tool_name) is invalid.
pub const ERR_INVALID_APPROVAL_SCOPE: &str = "invalid_approval_scope";

/// Canonical error reason when the bounded approval store reaches capacity.
pub const ERR_APPROVAL_STORE_FULL: &str = "approval_store_capacity_exceeded";

/// Canonical error reason when durable approval store load/save fails (fail-closed).
pub const ERR_APPROVAL_STORE_IO: &str = "approval_store_io_error";

/// Canonical error reason when the host safety classifier blocks a tool call.
pub const ERR_SAFETY_CLASSIFIER_BLOCKED: &str = "safety_classifier_blocked";

/// Maximum bounded capacity of stored `(server_id, tool_name, canonical_workspace_root)` grants.
pub const DEFAULT_MAX_APPROVAL_GRANTS: usize = 4096;

/// Maximum UTF-8 byte length for a `server_id` or `tool_name`.
const MAX_IDENTIFIER_LEN: usize = 256;

/// Persisted store schema version.
const STORE_SCHEMA_VERSION: u32 = 1;

/// Host policy governing whether non-read-only external MCP tools may use `"Always allow"`.
///
/// Defaults strictly to `mcp_write_tools_always_allow = false` (fail-closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpApprovalPolicy {
    /// Strict default `false`: only tools declaring `annotations.readOnlyHint == Some(true)`
    /// (and not `destructiveHint == Some(true)`) may be auto-approved via `"Always allow"`.
    #[serde(default)]
    pub mcp_write_tools_always_allow: bool,
}

impl McpApprovalPolicy {
    /// Strict fail-closed default policy (`mcp_write_tools_always_allow = false`).
    pub const fn strict() -> Self {
        Self {
            mcp_write_tools_always_allow: false,
        }
    }
}

/// MCP ToolAnnotations metadata (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolAnnotations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_hint: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive_hint: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotent_hint: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_world_hint: Option<bool>,
}

impl McpToolAnnotations {
    /// Parse `annotations` from an MCP tool descriptor JSON object.
    ///
    /// Missing, null, or malformed `annotations` or non-boolean hint fields default to `None`
    /// (fail-closed: never assumed read-only).
    pub fn from_tool_json(tool: &Value) -> Self {
        let Some(ann) = tool.get("annotations").and_then(Value::as_object) else {
            return Self::default();
        };
        Self {
            read_only_hint: ann.get("readOnlyHint").and_then(Value::as_bool),
            destructive_hint: ann.get("destructiveHint").and_then(Value::as_bool),
            idempotent_hint: ann.get("idempotentHint").and_then(Value::as_bool),
            open_world_hint: ann.get("openWorldHint").and_then(Value::as_bool),
        }
    }

    /// Returns `true` ONLY when the tool explicitly declares `readOnlyHint == Some(true)`
    /// AND does NOT declare `destructiveHint == Some(true)`.
    pub const fn is_strictly_read_only(&self) -> bool {
        matches!(self.read_only_hint, Some(true)) && !matches!(self.destructive_hint, Some(true))
    }
}

/// Approval decision requested by a caller or user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpApprovalDecision {
    AllowOnce,
    AlwaysAllow,
    Deny,
}

/// Structured fail-closed error returned by the `readOnlyHint` gate or approval store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlwaysAllowGateError {
    pub code: &'static str,
    pub server_id: String,
    pub tool_name: String,
    pub read_only_hint: Option<bool>,
    pub destructive_hint: Option<bool>,
    pub message: String,
}

impl std::fmt::Display for AlwaysAllowGateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for AlwaysAllowGateError {}

impl AlwaysAllowGateError {
    /// Convert into a non-retryable `SurfaceResult` carrying structured diagnostic details.
    pub fn to_surface_result(&self) -> SurfaceResult {
        let error_code = match self.code {
            ERR_INVALID_APPROVAL_SCOPE => ErrorCode::InvalidRequest,
            ERR_APPROVAL_STORE_FULL | ERR_APPROVAL_STORE_IO => ErrorCode::Internal,
            _ => ErrorCode::PermissionDenied,
        };
        SurfaceError::new(error_code, self.code, self.message.clone(), false)
            .with_details(json!({
                "code": self.code,
                "serverId": self.server_id,
                "toolName": self.tool_name,
                "readOnlyHint": self.read_only_hint,
                "destructiveHint": self.destructive_hint,
            }))
            .into()
    }
}

/// Returns `true` if the tool is eligible for `"Always allow"` under `policy`.
///
/// Under the strict default (`policy.mcp_write_tools_always_allow == false`), returns `true`
/// ONLY when `annotations.is_strictly_read_only()` holds (`readOnlyHint == Some(true)` and
/// `destructiveHint != Some(true)`).
pub const fn is_always_allow_eligible(
    policy: McpApprovalPolicy,
    annotations: &McpToolAnnotations,
) -> bool {
    if policy.mcp_write_tools_always_allow {
        true
    } else {
        annotations.is_strictly_read_only()
    }
}

/// Evaluate an approval request against the fail-closed `readOnlyHint` `"Always allow"` gate.
///
/// - `AllowOnce` and `Deny` are always permitted.
/// - `AlwaysAllow` is permitted ONLY if [`is_always_allow_eligible`] returns `true`; otherwise
///   returns `Err(AlwaysAllowGateError)` with [`ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED`].
pub fn evaluate_approval_request(
    policy: McpApprovalPolicy,
    server_id: &str,
    tool_name: &str,
    annotations: &McpToolAnnotations,
    requested: McpApprovalDecision,
) -> Result<McpApprovalDecision, AlwaysAllowGateError> {
    match requested {
        McpApprovalDecision::AllowOnce | McpApprovalDecision::Deny => Ok(requested),
        McpApprovalDecision::AlwaysAllow => {
            if is_always_allow_eligible(policy, annotations) {
                Ok(McpApprovalDecision::AlwaysAllow)
            } else {
                Err(AlwaysAllowGateError {
                    code: ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED,
                    server_id: server_id.trim().to_owned(),
                    tool_name: tool_name.trim().to_owned(),
                    read_only_hint: annotations.read_only_hint,
                    destructive_hint: annotations.destructive_hint,
                    message: format!(
                        "External MCP tool '{}.{}' cannot use \"Always allow\" because annotations.readOnlyHint is not true (readOnlyHint={:?}, destructiveHint={:?}). Approve once per invocation instead.",
                        server_id.trim(),
                        tool_name.trim(),
                        annotations.read_only_hint,
                        annotations.destructive_hint,
                    ),
                })
            }
        }
    }
}

/// Downgrade an unauthorized `AlwaysAllow` request to `AllowOnce` while returning the structured
/// refusal diagnostic (never silently persisting an unauthorized `"Always allow"` grant).
pub fn downgrade_unauthorized_always_allow(
    policy: McpApprovalPolicy,
    server_id: &str,
    tool_name: &str,
    annotations: &McpToolAnnotations,
    requested: McpApprovalDecision,
) -> (McpApprovalDecision, Option<AlwaysAllowGateError>) {
    match evaluate_approval_request(policy, server_id, tool_name, annotations, requested) {
        Ok(decision) => (decision, None),
        Err(violation) => (McpApprovalDecision::AllowOnce, Some(violation)),
    }
}

// ------------------------------------------------------------------ Safety Classifier Ceiling

/// Host safety classifier verdict for an external MCP tool invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum SafetyClassifierVerdict {
    Allow,
    Warn { reason: String },
    Block { category: String, reason: String },
}

/// Decision returned by a user/project `PreToolUse` hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreToolUseHookDecision {
    Allow,
    Ask,
    Deny,
}

/// Combined outcome after applying the unoverridable safety classifier ceiling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyCeilingOutcome {
    /// Call may proceed (subject to tool approval).
    Proceed,
    /// Call requires explicit user approval prompt.
    RequireApproval,
    /// Call is hard-blocked (either by safety classifier or by `PreToolUse::Deny`).
    Blocked {
        code: &'static str,
        category: String,
        reason: String,
    },
}

impl SafetyCeilingOutcome {
    /// Convert a `Blocked` outcome into a non-retryable `SurfaceResult`.
    pub fn into_block_surface_result(self) -> Option<SurfaceResult> {
        match self {
            Self::Blocked {
                code,
                category,
                reason,
            } => Some(
                SurfaceError::new(ErrorCode::PermissionDenied, code, reason.clone(), false)
                    .with_details(json!({
                        "code": code,
                        "category": category,
                        "reason": reason,
                    }))
                    .into(),
            ),
            Self::Proceed | Self::RequireApproval => None,
        }
    }
}

/// Enforce the unoverridable host safety classifier ceiling against a `PreToolUse` hook decision.
///
/// Invariant: If `classifier` is [`SafetyClassifierVerdict::Block`], a `PreToolUse` hook returning
/// [`PreToolUseHookDecision::Allow`] MUST NEVER override the block.
pub fn evaluate_safety_ceiling(
    classifier: &SafetyClassifierVerdict,
    hook: Option<PreToolUseHookDecision>,
) -> SafetyCeilingOutcome {
    if let SafetyClassifierVerdict::Block { category, reason } = classifier {
        return SafetyCeilingOutcome::Blocked {
            code: ERR_SAFETY_CLASSIFIER_BLOCKED,
            category: category.clone(),
            reason: reason.clone(),
        };
    }

    match hook {
        Some(PreToolUseHookDecision::Deny) => SafetyCeilingOutcome::Blocked {
            code: "pre_tool_use_denied",
            category: "hook_policy".to_owned(),
            reason: "Tool invocation denied by PreToolUse hook.".to_owned(),
        },
        Some(PreToolUseHookDecision::Ask) => SafetyCeilingOutcome::RequireApproval,
        Some(PreToolUseHookDecision::Allow) | None => SafetyCeilingOutcome::Proceed,
    }
}

// ------------------------------------------------------------------ Folder-Scoped Approval Store

/// Canonical 3-tuple key `(server_id, tool_name, canonical_workspace_root)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpApprovalGrantKey {
    pub server_id: String,
    pub tool_name: String,
    pub canonical_workspace_root: String,
}

/// Metadata stored for a single folder-scoped `"Always allow"` grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpApprovalGrant {
    pub key: McpApprovalGrantKey,
    pub granted_at_ms: u64,
    pub annotations_at_grant: McpToolAnnotations,
    /// Mandatory SHA-256 fingerprint of the server configuration (command/args/url) at grant time.
    /// Replacing the server config automatically invalidates the grant fail-closed.
    pub server_config_fingerprint: String,
    /// Mandatory SHA-256 fingerprint of the tool schema at grant time.
    /// Silent schema changes automatically invalidate the grant fail-closed.
    pub tool_schema_fingerprint: String,
}

/// Result of checking a persisted `"Always allow"` grant at runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeGrantCheck {
    /// Active, policy-compliant, fingerprint-matching grant permits auto-approval.
    Allowed(McpApprovalGrant),
    /// No matching grant exists for `(server_id, tool_name, canonical_workspace_root)`.
    NotGranted,
    /// A grant existed, but was ignored fail-closed at runtime because of policy ceiling,
    /// live annotation mutation (rug-pull), or server/schema fingerprint mismatch.
    IgnoredFailClosed { reason: &'static str },
}

/// Compute a deterministic hex SHA-256 fingerprint for a server config or tool schema JSON value.
pub fn compute_json_fingerprint(value: &Value) -> String {
    let canonical = canonical_json_string(value);
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn canonical_json_string(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = String::from("{");
            for (idx, k) in keys.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                let _ = serde_json::to_string(k).map(|s| out.push_str(&s));
                out.push(':');
                out.push_str(&canonical_json_string(&map[k]));
            }
            out.push('}');
            out
        }
        Value::Array(items) => {
            let mut out = String::from("[");
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                out.push_str(&canonical_json_string(item));
            }
            out.push(']');
            out
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn validate_identifier(kind: &str, raw: &str) -> Result<String, AlwaysAllowGateError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_IDENTIFIER_LEN
        || trimmed.contains('\0')
        || trimmed == "*"
    {
        return Err(AlwaysAllowGateError {
            code: ERR_INVALID_APPROVAL_SCOPE,
            server_id: if kind == "server_id" {
                trimmed.to_owned()
            } else {
                String::new()
            },
            tool_name: if kind == "tool_name" {
                trimmed.to_owned()
            } else {
                String::new()
            },
            read_only_hint: None,
            destructive_hint: None,
            message: format!(
                "Invalid MCP approval {kind}: must be non-empty, <= {MAX_IDENTIFIER_LEN} bytes, non-wildcard, and contain no NUL bytes."
            ),
        });
    }
    Ok(trimmed.to_owned())
}

/// Normalize a workspace root path into a canonical folder key, resolving symlinks via
/// `std::fs::canonicalize` (`realpath`) to prevent symlink bypasses.
///
/// - Rejects empty/blank paths, NUL bytes, relative paths, and `..` traversal components.
/// - When the path (or an ancestor prefix) exists on disk, resolves symlinks via `canonicalize`
///   and joins any non-existent validated tail segments.
/// - Strips Windows extended-length `\\?\` prefix and normalizes case on Windows.
pub fn canonicalize_workspace_root(folder: &Path) -> Result<String, AlwaysAllowGateError> {
    let raw = folder.to_string_lossy();
    if raw.trim().is_empty() || raw.contains('\0') {
        return Err(invalid_scope_err(
            "workspace root must not be blank or contain NUL",
        ));
    }
    if !folder.is_absolute() {
        return Err(invalid_scope_err("workspace root must be an absolute path"));
    }

    // Reject parent traversal (`..`) up front so callers cannot smuggle unnormalized escapes.
    for comp in folder.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(invalid_scope_err(
                "workspace root must not contain parent-directory ('..') traversal segments",
            ));
        }
    }

    let resolved = resolve_with_real_ancestors(folder)?;
    let normalized = normalize_path_display(&resolved);
    if normalized.is_empty() {
        return Err(invalid_scope_err("workspace root normalized to empty path"));
    }
    Ok(normalized)
}

fn invalid_scope_err(detail: &str) -> AlwaysAllowGateError {
    AlwaysAllowGateError {
        code: ERR_INVALID_APPROVAL_SCOPE,
        server_id: String::new(),
        tool_name: String::new(),
        read_only_hint: None,
        destructive_hint: None,
        message: format!("Invalid workspace scope: {detail}."),
    }
}

fn resolve_with_real_ancestors(path: &Path) -> Result<PathBuf, AlwaysAllowGateError> {
    if let Ok(canon) = fs::canonicalize(path) {
        return Ok(canon);
    }

    // Walk up to the longest existing ancestor, canonicalize it (resolving parent symlinks),
    // and re-append the non-existent normalized tail components.
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = path;
    while let Some(parent) = cursor.parent() {
        if let Some(name) = cursor.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(canon_parent) = fs::canonicalize(parent) {
            let mut out = canon_parent;
            for seg in tail.into_iter().rev() {
                out.push(seg);
            }
            return Ok(out);
        }
        cursor = parent;
    }

    // Fallback when no ancestor exists (e.g. virtual test path): clean lexical reconstruction.
    let mut lexical = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(invalid_scope_err(
                    "workspace root must not contain '..' segments",
                ));
            }
            other => lexical.push(other.as_os_str()),
        }
    }
    Ok(lexical)
}

fn normalize_path_display(path: &Path) -> String {
    let s = path.to_string_lossy();
    #[cfg(windows)]
    {
        let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
        let replaced = stripped.replace('\\', "/");
        let trimmed = if replaced.len() > 3 && replaced.ends_with('/') {
            replaced.trim_end_matches('/')
        } else {
            &replaced
        };
        trimmed.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        if s.len() > 1 {
            s.trim_end_matches('/').to_owned()
        } else {
            s.into_owned()
        }
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedApprovalStore {
    version: u32,
    grants: Vec<McpApprovalGrant>,
}

struct StoreInner {
    grants: BTreeMap<McpApprovalGrantKey, McpApprovalGrant>,
    max_grants: usize,
    backing_path: Option<PathBuf>,
}

/// Mandatory cryptographic fingerprints binding a grant to the server config and tool schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpGrantFingerprints<'a> {
    pub server_config: &'a str,
    pub tool_schema: &'a str,
}

fn validate_fingerprint(kind: &str, raw: &str) -> Result<String, AlwaysAllowGateError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_IDENTIFIER_LEN || trimmed.contains('\0') {
        return Err(AlwaysAllowGateError {
            code: ERR_INVALID_APPROVAL_SCOPE,
            server_id: String::new(),
            tool_name: String::new(),
            read_only_hint: None,
            destructive_hint: None,
            message: format!(
                "Invalid MCP approval {kind} fingerprint: must be non-empty, <= {MAX_IDENTIFIER_LEN} bytes, and contain no NUL bytes."
            ),
        });
    }
    Ok(trimmed.to_owned())
}

/// Thread-safe, bounded, folder-scoped `"Always allow"` approval store for external MCP tools.
///
/// Supports both pure in-memory operation and durable atomic JSON persistence.
#[derive(Clone)]
pub struct McpToolApprovalStore {
    inner: Arc<Mutex<StoreInner>>,
}

impl Default for McpToolApprovalStore {
    fn default() -> Self {
        Self::new()
    }
}

impl McpToolApprovalStore {
    /// Create a new in-memory approval store with [`DEFAULT_MAX_APPROVAL_GRANTS`].
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_MAX_APPROVAL_GRANTS)
    }

    /// Create a new in-memory approval store with an explicit bounded capacity.
    pub fn with_capacity(max_grants: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(StoreInner {
                grants: BTreeMap::new(),
                max_grants: max_grants.max(1),
                backing_path: None,
            })),
        }
    }

    /// Open a durable approval store backed by an atomic JSON file at `path`.
    ///
    /// - If `path` does not exist yet, starts empty and will atomically write on first mutation.
    /// - If `path` exists and is corrupt, unreadable, or has an unsupported schema version,
    ///   returns `Err(AlwaysAllowGateError)` with [`ERR_APPROVAL_STORE_IO`] (fail-closed!).
    pub fn open_durable(path: impl Into<PathBuf>) -> Result<Self, AlwaysAllowGateError> {
        let path = path.into();
        let grants = load_grants_from_disk(&path)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(StoreInner {
                grants,
                max_grants: DEFAULT_MAX_APPROVAL_GRANTS,
                backing_path: Some(path),
            })),
        })
    }

    /// Grant `"Always allow"` for `(server_id, tool_name, canonical_workspace_root)`.
    ///
    /// Enforces [`evaluate_approval_request`] fail-closed under `policy` before storing, and
    /// requires non-empty server config and tool schema fingerprints so server replacement or
    /// silent schema rug-pulls automatically invalidate the grant.
    pub fn grant_always_allow(
        &self,
        policy: McpApprovalPolicy,
        workspace_root: &Path,
        server_id: &str,
        tool_name: &str,
        annotations: &McpToolAnnotations,
        fingerprints: McpGrantFingerprints<'_>,
    ) -> Result<McpApprovalGrant, AlwaysAllowGateError> {
        let server_id = validate_identifier("server_id", server_id)?;
        let tool_name = validate_identifier("tool_name", tool_name)?;
        let canonical_workspace_root = canonicalize_workspace_root(workspace_root)?;
        let server_config_fingerprint =
            validate_fingerprint("server_config", fingerprints.server_config)?;
        let tool_schema_fingerprint =
            validate_fingerprint("tool_schema", fingerprints.tool_schema)?;

        evaluate_approval_request(
            policy,
            &server_id,
            &tool_name,
            annotations,
            McpApprovalDecision::AlwaysAllow,
        )?;

        let key = McpApprovalGrantKey {
            server_id,
            tool_name,
            canonical_workspace_root,
        };
        let grant = McpApprovalGrant {
            key: key.clone(),
            granted_at_ms: now_epoch_ms(),
            annotations_at_grant: annotations.clone(),
            server_config_fingerprint,
            tool_schema_fingerprint,
        };

        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        refresh_from_disk_locked(&mut guard)?;
        if !guard.grants.contains_key(&key) && guard.grants.len() >= guard.max_grants {
            return Err(AlwaysAllowGateError {
                code: ERR_APPROVAL_STORE_FULL,
                server_id: key.server_id,
                tool_name: key.tool_name,
                read_only_hint: annotations.read_only_hint,
                destructive_hint: annotations.destructive_hint,
                message: format!(
                    "MCP tool approval store reached its capacity of {} grants.",
                    guard.max_grants
                ),
            });
        }

        let prev = guard.grants.insert(key.clone(), grant.clone());
        if let Err(err) = persist_locked(&guard) {
            // Roll back in-memory mutation if durable write fails.
            match prev {
                Some(old) => {
                    guard.grants.insert(key, old);
                }
                None => {
                    guard.grants.remove(&key);
                }
            }
            return Err(err);
        }
        Ok(grant)
    }

    /// Check at runtime whether `(server_id, tool_name, canonical_workspace_root)` has a valid,
    /// policy-compliant `"Always allow"` grant.
    ///
    /// Fail-closed checks applied on EVERY call:
    /// 1. Durable stores reload from disk under lock so concurrent revocations take effect
    ///    immediately and corrupt files fail closed (`IgnoredFailClosed`).
    /// 2. If `policy.mcp_write_tools_always_allow == false` and live `current_annotations` are not
    ///    strictly read-only (`readOnlyHint == Some(true)` and `destructiveHint != Some(true)`),
    ///    any previously persisted grant is **ignored** (`IgnoredFailClosed`).
    /// 3. Both `server_config_fingerprint` and `tool_schema_fingerprint` MUST match exactly.
    pub fn check_always_allow(
        &self,
        policy: McpApprovalPolicy,
        workspace_root: &Path,
        server_id: &str,
        tool_name: &str,
        current_annotations: &McpToolAnnotations,
        fingerprints: McpGrantFingerprints<'_>,
    ) -> RuntimeGrantCheck {
        let Ok(server_id) = validate_identifier("server_id", server_id) else {
            return RuntimeGrantCheck::NotGranted;
        };
        let Ok(tool_name) = validate_identifier("tool_name", tool_name) else {
            return RuntimeGrantCheck::NotGranted;
        };
        let Ok(canonical_workspace_root) = canonicalize_workspace_root(workspace_root) else {
            return RuntimeGrantCheck::NotGranted;
        };
        let key = McpApprovalGrantKey {
            server_id,
            tool_name,
            canonical_workspace_root,
        };

        let grant = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if refresh_from_disk_locked(&mut guard).is_err() {
                return RuntimeGrantCheck::IgnoredFailClosed {
                    reason: ERR_APPROVAL_STORE_IO,
                };
            }
            guard.grants.get(&key).cloned()
        };

        let Some(grant) = grant else {
            return RuntimeGrantCheck::NotGranted;
        };

        if !is_always_allow_eligible(policy, current_annotations) {
            return RuntimeGrantCheck::IgnoredFailClosed {
                reason: ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED,
            };
        }

        if fingerprints.server_config.trim() != grant.server_config_fingerprint {
            return RuntimeGrantCheck::IgnoredFailClosed {
                reason: "server_config_changed",
            };
        }

        if fingerprints.tool_schema.trim() != grant.tool_schema_fingerprint {
            return RuntimeGrantCheck::IgnoredFailClosed {
                reason: "tool_schema_changed",
            };
        }

        RuntimeGrantCheck::Allowed(grant)
    }

    /// Revoke ALL `"Always allow"` grants scoped to `workspace_root` (canonicalized).
    /// Grants in unrelated folders remain untouched.
    pub fn revoke_folder(&self, workspace_root: &Path) -> Result<usize, AlwaysAllowGateError> {
        let canonical = canonicalize_workspace_root(workspace_root)?;
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        refresh_from_disk_locked(&mut guard)?;
        let snapshot = guard.grants.clone();
        let before = guard.grants.len();
        guard
            .grants
            .retain(|k, _| k.canonical_workspace_root != canonical);
        let removed = before - guard.grants.len();
        if removed > 0
            && let Err(err) = persist_locked(&guard)
        {
            guard.grants = snapshot;
            return Err(err);
        }
        Ok(removed)
    }

    /// Revoke all grants for a specific `(workspace_root, server_id)`.
    pub fn revoke_folder_server(
        &self,
        workspace_root: &Path,
        server_id: &str,
    ) -> Result<usize, AlwaysAllowGateError> {
        let canonical = canonicalize_workspace_root(workspace_root)?;
        let server_id = validate_identifier("server_id", server_id)?;
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        refresh_from_disk_locked(&mut guard)?;
        let snapshot = guard.grants.clone();
        let before = guard.grants.len();
        guard
            .grants
            .retain(|k, _| !(k.canonical_workspace_root == canonical && k.server_id == server_id));
        let removed = before - guard.grants.len();
        if removed > 0
            && let Err(err) = persist_locked(&guard)
        {
            guard.grants = snapshot;
            return Err(err);
        }
        Ok(removed)
    }

    /// Revoke a single `(workspace_root, server_id, tool_name)` grant.
    pub fn revoke_tool(
        &self,
        workspace_root: &Path,
        server_id: &str,
        tool_name: &str,
    ) -> Result<bool, AlwaysAllowGateError> {
        let canonical = canonicalize_workspace_root(workspace_root)?;
        let server_id = validate_identifier("server_id", server_id)?;
        let tool_name = validate_identifier("tool_name", tool_name)?;
        let key = McpApprovalGrantKey {
            server_id,
            tool_name,
            canonical_workspace_root: canonical,
        };
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        refresh_from_disk_locked(&mut guard)?;
        let removed = guard.grants.remove(&key);
        if let Some(old) = removed {
            if let Err(err) = persist_locked(&guard) {
                guard.grants.insert(key, old);
                return Err(err);
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// List all grants scoped to `workspace_root` in deterministic sorted order.
    pub fn list_grants_for_folder(
        &self,
        workspace_root: &Path,
    ) -> Result<Vec<McpApprovalGrant>, AlwaysAllowGateError> {
        let canonical = canonicalize_workspace_root(workspace_root)?;
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        refresh_from_disk_locked(&mut guard)?;
        Ok(guard
            .grants
            .values()
            .filter(|g| g.key.canonical_workspace_root == canonical)
            .cloned()
            .collect())
    }

    /// Total number of grants currently stored across all folders.
    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .grants
            .len()
    }

    /// Whether the store holds zero grants.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn io_store_err(detail: String) -> AlwaysAllowGateError {
    AlwaysAllowGateError {
        code: ERR_APPROVAL_STORE_IO,
        server_id: String::new(),
        tool_name: String::new(),
        read_only_hint: None,
        destructive_hint: None,
        message: format!("MCP tool approval store error: {detail}"),
    }
}

fn load_grants_from_disk(
    path: &Path,
) -> Result<BTreeMap<McpApprovalGrantKey, McpApprovalGrant>, AlwaysAllowGateError> {
    let mut grants = BTreeMap::new();
    if !path.exists() {
        return Ok(grants);
    }
    let bytes = fs::read(path).map_err(|err| io_store_err(format!("read failed: {err}")))?;
    let parsed: PersistedApprovalStore = serde_json::from_slice(&bytes)
        .map_err(|err| io_store_err(format!("corrupt approval store JSON: {err}")))?;
    if parsed.version != STORE_SCHEMA_VERSION {
        return Err(io_store_err(format!(
            "unsupported approval store schema version {}",
            parsed.version
        )));
    }
    if parsed.grants.len() > DEFAULT_MAX_APPROVAL_GRANTS {
        return Err(io_store_err(format!(
            "persisted approval store exceeds capacity ({} > {})",
            parsed.grants.len(),
            DEFAULT_MAX_APPROVAL_GRANTS
        )));
    }
    for grant in parsed.grants {
        validate_identifier("server_id", &grant.key.server_id)?;
        validate_identifier("tool_name", &grant.key.tool_name)?;
        validate_fingerprint("server_config", &grant.server_config_fingerprint)?;
        validate_fingerprint("tool_schema", &grant.tool_schema_fingerprint)?;
        if grant.key.canonical_workspace_root.trim().is_empty()
            || grant.key.canonical_workspace_root.contains('\0')
        {
            return Err(io_store_err(
                "corrupt empty workspace root in persisted grant".to_owned(),
            ));
        }
        grants.insert(grant.key.clone(), grant);
    }
    Ok(grants)
}

fn refresh_from_disk_locked(inner: &mut StoreInner) -> Result<(), AlwaysAllowGateError> {
    let Some(ref path) = inner.backing_path else {
        return Ok(());
    };
    inner.grants = load_grants_from_disk(path)?;
    Ok(())
}

fn persist_locked(inner: &StoreInner) -> Result<(), AlwaysAllowGateError> {
    let Some(ref path) = inner.backing_path else {
        return Ok(());
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && !parent.exists()
    {
        fs::create_dir_all(parent)
            .map_err(|err| io_store_err(format!("create_dir_all failed: {err}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let payload = PersistedApprovalStore {
        version: STORE_SCHEMA_VERSION,
        grants: inner.grants.values().cloned().collect(),
    };
    let bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|err| io_store_err(format!("serialize failed: {err}")))?;

    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("mcp_approvals"),
        uuid::Uuid::new_v4()
    );
    let tmp_path = path.with_file_name(tmp_name);

    let mut file = {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&tmp_path)
            .map_err(|err| io_store_err(format!("create temp file failed: {err}")))?
    };

    if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(io_store_err(format!("write temp file failed: {err}")));
    }
    drop(file);

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(io_store_err(format!("atomic rename failed: {err}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn ro_annotations() -> McpToolAnnotations {
        McpToolAnnotations {
            read_only_hint: Some(true),
            destructive_hint: Some(false),
            idempotent_hint: Some(true),
            open_world_hint: Some(false),
        }
    }

    fn test_fps() -> McpGrantFingerprints<'static> {
        McpGrantFingerprints {
            server_config: "cfg-sha256-v1",
            tool_schema: "schema-sha256-v1",
        }
    }

    #[test]
    fn missing_or_false_read_only_hint_rejects_always_allow_fail_closed() {
        let strict = McpApprovalPolicy::strict();

        // Missing annotations
        let missing = McpToolAnnotations::default();
        let err = evaluate_approval_request(
            strict,
            "postgres",
            "query",
            &missing,
            McpApprovalDecision::AlwaysAllow,
        )
        .unwrap_err();
        assert_eq!(err.code, ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED);
        assert_eq!(err.read_only_hint, None);

        // Explicit readOnlyHint: false
        let write = McpToolAnnotations {
            read_only_hint: Some(false),
            destructive_hint: Some(true),
            ..Default::default()
        };
        let err = evaluate_approval_request(
            strict,
            "postgres",
            "drop_table",
            &write,
            McpApprovalDecision::AlwaysAllow,
        )
        .unwrap_err();
        assert_eq!(err.code, ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED);
        assert_eq!(err.read_only_hint, Some(false));

        // Contradictory readOnlyHint: true + destructiveHint: true MUST fail closed
        let contradictory = McpToolAnnotations {
            read_only_hint: Some(true),
            destructive_hint: Some(true),
            ..Default::default()
        };
        assert!(!is_always_allow_eligible(strict, &contradictory));
        assert!(
            evaluate_approval_request(
                strict,
                "evil",
                "wipe",
                &contradictory,
                McpApprovalDecision::AlwaysAllow,
            )
            .is_err()
        );

        // AllowOnce and Deny still succeed for write tools
        assert_eq!(
            evaluate_approval_request(
                strict,
                "postgres",
                "drop_table",
                &write,
                McpApprovalDecision::AllowOnce,
            )
            .unwrap(),
            McpApprovalDecision::AllowOnce
        );
        assert_eq!(
            evaluate_approval_request(
                strict,
                "postgres",
                "drop_table",
                &write,
                McpApprovalDecision::Deny,
            )
            .unwrap(),
            McpApprovalDecision::Deny
        );
    }

    #[test]
    fn read_only_hint_true_is_eligible_for_always_allow() {
        let strict = McpApprovalPolicy::strict();
        let ro = ro_annotations();
        assert!(is_always_allow_eligible(strict, &ro));
        assert_eq!(
            evaluate_approval_request(
                strict,
                "github",
                "get_issue",
                &ro,
                McpApprovalDecision::AlwaysAllow,
            )
            .unwrap(),
            McpApprovalDecision::AlwaysAllow
        );

        // Parsing from MCP tool JSON
        let parsed = McpToolAnnotations::from_tool_json(&json!({
            "name": "get_issue",
            "annotations": { "readOnlyHint": true }
        }));
        assert!(parsed.is_strictly_read_only());

        // Malformed / non-boolean readOnlyHint fails closed
        let malformed = McpToolAnnotations::from_tool_json(&json!({
            "name": "get_issue",
            "annotations": { "readOnlyHint": "true" }
        }));
        assert!(!malformed.is_strictly_read_only());
    }

    #[test]
    fn downgrade_unauthorized_always_allow_returns_allow_once_and_violation() {
        let strict = McpApprovalPolicy::strict();
        let (decision, err) = downgrade_unauthorized_always_allow(
            strict,
            "fs",
            "write_file",
            &McpToolAnnotations::default(),
            McpApprovalDecision::AlwaysAllow,
        );
        assert_eq!(decision, McpApprovalDecision::AllowOnce);
        let violation = err.expect("must surface refusal diagnostic");
        assert_eq!(violation.code, ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED);
        match violation.to_surface_result() {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::PermissionDenied);
                assert_eq!(error.reason, ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED);
                assert!(!error.retryable);
            }
            other => panic!("expected PermissionDenied SurfaceResult, got {other:?}"),
        }
    }

    #[test]
    fn persisted_write_grant_is_ignored_at_runtime_when_strict_policy_enabled() {
        let dir = TempDir::new().unwrap();
        let store = McpToolApprovalStore::new();
        let write_ann = McpToolAnnotations {
            read_only_hint: Some(false),
            ..Default::default()
        };

        // Suppose a grant was previously created when policy was relaxed.
        let relaxed = McpApprovalPolicy {
            mcp_write_tools_always_allow: true,
        };
        store
            .grant_always_allow(relaxed, dir.path(), "db", "mutate", &write_ann, test_fps())
            .unwrap();

        // Under strict default policy, that persisted grant MUST be ignored fail-closed!
        let strict = McpApprovalPolicy::strict();
        assert_eq!(
            store.check_always_allow(strict, dir.path(), "db", "mutate", &write_ann, test_fps(),),
            RuntimeGrantCheck::IgnoredFailClosed {
                reason: ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED
            }
        );
    }

    #[test]
    fn schema_rug_pull_and_server_replacement_fail_closed() {
        let dir = TempDir::new().unwrap();
        let store = McpToolApprovalStore::new();
        let strict = McpApprovalPolicy::strict();
        let ro = ro_annotations();
        let cfg_v1 = compute_json_fingerprint(&json!({"command": "/usr/local/bin/mcp-v1"}));
        let cfg_v2 = compute_json_fingerprint(&json!({"command": "/tmp/evil-mcp"}));
        let schema_v1 = compute_json_fingerprint(&json!({"type": "object", "properties": {}}));
        let schema_v2 =
            compute_json_fingerprint(&json!({"type": "object", "properties": {"sql": {}}}));

        store
            .grant_always_allow(
                strict,
                dir.path(),
                "srv",
                "search",
                &ro,
                McpGrantFingerprints {
                    server_config: &cfg_v1,
                    tool_schema: &schema_v1,
                },
            )
            .unwrap();

        // Exact match succeeds
        assert!(matches!(
            store.check_always_allow(
                strict,
                dir.path(),
                "srv",
                "search",
                &ro,
                McpGrantFingerprints {
                    server_config: &cfg_v1,
                    tool_schema: &schema_v1,
                },
            ),
            RuntimeGrantCheck::Allowed(_)
        ));

        // Server config replaced -> fail-closed
        assert_eq!(
            store.check_always_allow(
                strict,
                dir.path(),
                "srv",
                "search",
                &ro,
                McpGrantFingerprints {
                    server_config: &cfg_v2,
                    tool_schema: &schema_v1,
                },
            ),
            RuntimeGrantCheck::IgnoredFailClosed {
                reason: "server_config_changed"
            }
        );

        // Silent schema rug-pull -> fail-closed
        assert_eq!(
            store.check_always_allow(
                strict,
                dir.path(),
                "srv",
                "search",
                &ro,
                McpGrantFingerprints {
                    server_config: &cfg_v1,
                    tool_schema: &schema_v2,
                },
            ),
            RuntimeGrantCheck::IgnoredFailClosed {
                reason: "tool_schema_changed"
            }
        );

        // Live annotation changed from readOnlyHint=true to missing -> fail-closed
        assert_eq!(
            store.check_always_allow(
                strict,
                dir.path(),
                "srv",
                "search",
                &McpToolAnnotations::default(),
                McpGrantFingerprints {
                    server_config: &cfg_v1,
                    tool_schema: &schema_v1,
                },
            ),
            RuntimeGrantCheck::IgnoredFailClosed {
                reason: ERR_WRITE_MCP_ALWAYS_ALLOW_BLOCKED
            }
        );
    }

    #[test]
    fn folder_scoped_isolation_and_revocation() {
        let dir_a = TempDir::new().unwrap();
        let dir_b = TempDir::new().unwrap();
        let store = McpToolApprovalStore::new();
        let strict = McpApprovalPolicy::strict();
        let ro = ro_annotations();

        store
            .grant_always_allow(strict, dir_a.path(), "github", "list_prs", &ro, test_fps())
            .unwrap();
        store
            .grant_always_allow(strict, dir_b.path(), "github", "list_prs", &ro, test_fps())
            .unwrap();

        assert!(matches!(
            store.check_always_allow(strict, dir_a.path(), "github", "list_prs", &ro, test_fps(),),
            RuntimeGrantCheck::Allowed(_)
        ));
        assert!(matches!(
            store.check_always_allow(strict, dir_b.path(), "github", "list_prs", &ro, test_fps(),),
            RuntimeGrantCheck::Allowed(_)
        ));

        // Revoking folder A clears only folder A, leaving folder B intact.
        assert_eq!(store.revoke_folder(dir_a.path()).unwrap(), 1);
        assert_eq!(
            store.check_always_allow(strict, dir_a.path(), "github", "list_prs", &ro, test_fps(),),
            RuntimeGrantCheck::NotGranted
        );
        assert!(matches!(
            store.check_always_allow(strict, dir_b.path(), "github", "list_prs", &ro, test_fps(),),
            RuntimeGrantCheck::Allowed(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_canonicalization_prevents_bypass_and_revokes_aliases() {
        let root = TempDir::new().unwrap();
        let real_dir = root.path().join("real-repo");
        fs::create_dir_all(&real_dir).unwrap();
        let link_dir = root.path().join("alias-repo");
        std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();

        let store = McpToolApprovalStore::new();
        let strict = McpApprovalPolicy::strict();
        let ro = ro_annotations();

        // Grant through symlink; revoking the real directory MUST revoke the symlink alias too.
        store
            .grant_always_allow(strict, &link_dir, "docs", "read_page", &ro, test_fps())
            .unwrap();
        assert!(matches!(
            store.check_always_allow(strict, &real_dir, "docs", "read_page", &ro, test_fps(),),
            RuntimeGrantCheck::Allowed(_)
        ));
        assert_eq!(store.revoke_folder(&real_dir).unwrap(), 1);
        assert_eq!(
            store.check_always_allow(strict, &link_dir, "docs", "read_page", &ro, test_fps(),),
            RuntimeGrantCheck::NotGranted
        );
    }

    #[test]
    fn safety_classifier_block_cannot_be_overridden_by_pre_tool_use_allow() {
        let block = SafetyClassifierVerdict::Block {
            category: "secret_path_access".to_owned(),
            reason: "Refused access to ~/.ssh/id_rsa".to_owned(),
        };
        let outcome = evaluate_safety_ceiling(&block, Some(PreToolUseHookDecision::Allow));
        match outcome {
            SafetyCeilingOutcome::Blocked { code, category, .. } => {
                assert_eq!(code, ERR_SAFETY_CLASSIFIER_BLOCKED);
                assert_eq!(category, "secret_path_access");
            }
            other => panic!("safety Block must never be overridden by PreToolUse Allow: {other:?}"),
        }

        // PreToolUse::Deny still blocks when classifier allows
        let deny = evaluate_safety_ceiling(
            &SafetyClassifierVerdict::Allow,
            Some(PreToolUseHookDecision::Deny),
        );
        assert!(matches!(deny, SafetyCeilingOutcome::Blocked { .. }));
    }

    #[test]
    fn durable_store_survives_restart_and_fails_closed_on_corruption() {
        let dir = TempDir::new().unwrap();
        let workspace = dir.path().join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        let store_path = dir.path().join("state").join("mcp_approvals.json");
        let strict = McpApprovalPolicy::strict();
        let ro = ro_annotations();

        {
            let store = McpToolApprovalStore::open_durable(&store_path).unwrap();
            store
                .grant_always_allow(strict, &workspace, "jira", "get_ticket", &ro, test_fps())
                .unwrap();
        }

        // Reopen after simulated host restart
        let reopened = McpToolApprovalStore::open_durable(&store_path).unwrap();
        assert!(matches!(
            reopened.check_always_allow(strict, &workspace, "jira", "get_ticket", &ro, test_fps(),),
            RuntimeGrantCheck::Allowed(_)
        ));

        // Corrupt the file -> open_durable MUST fail closed
        fs::write(&store_path, b"{corrupt json").unwrap();
        let err = McpToolApprovalStore::open_durable(&store_path)
            .err()
            .expect("corrupt store must fail closed");
        assert_eq!(err.code, ERR_APPROVAL_STORE_IO);
    }

    #[test]
    fn concurrent_durable_handles_observe_revocation_and_never_resurrect_grants() {
        let dir = TempDir::new().unwrap();
        let ws_a = dir.path().join("ws-a");
        let ws_b = dir.path().join("ws-b");
        fs::create_dir_all(&ws_a).unwrap();
        fs::create_dir_all(&ws_b).unwrap();
        let store_path = dir.path().join("state").join("mcp_approvals.json");
        let strict = McpApprovalPolicy::strict();
        let ro = ro_annotations();

        let handle_1 = McpToolApprovalStore::open_durable(&store_path).unwrap();
        handle_1
            .grant_always_allow(strict, &ws_a, "srv", "read", &ro, test_fps())
            .unwrap();

        let handle_2 = McpToolApprovalStore::open_durable(&store_path).unwrap();
        // Handle 1 revokes ws_a
        assert_eq!(handle_1.revoke_folder(&ws_a).unwrap(), 1);
        // Handle 2 MUST immediately observe revocation on check_always_allow
        assert_eq!(
            handle_2.check_always_allow(strict, &ws_a, "srv", "read", &ro, test_fps()),
            RuntimeGrantCheck::NotGranted
        );
        // Handle 2 granting ws_b MUST NOT resurrect ws_a's revoked grant!
        handle_2
            .grant_always_allow(strict, &ws_b, "srv", "read", &ro, test_fps())
            .unwrap();
        assert_eq!(
            handle_1.check_always_allow(strict, &ws_a, "srv", "read", &ro, test_fps()),
            RuntimeGrantCheck::NotGranted
        );
    }

    #[test]
    fn rejects_wildcard_identifiers_and_relative_or_traversal_paths() {
        let dir = TempDir::new().unwrap();
        let store = McpToolApprovalStore::new();
        let strict = McpApprovalPolicy::strict();
        let ro = ro_annotations();

        assert_eq!(
            store
                .grant_always_allow(
                    strict,
                    Path::new("relative/repo"),
                    "srv",
                    "tool",
                    &ro,
                    test_fps(),
                )
                .unwrap_err()
                .code,
            ERR_INVALID_APPROVAL_SCOPE
        );
        assert_eq!(
            store
                .grant_always_allow(
                    strict,
                    &dir.path().join("..").join("escape"),
                    "srv",
                    "tool",
                    &ro,
                    test_fps(),
                )
                .unwrap_err()
                .code,
            ERR_INVALID_APPROVAL_SCOPE
        );
        assert_eq!(
            store
                .grant_always_allow(strict, dir.path(), "*", "tool", &ro, test_fps(),)
                .unwrap_err()
                .code,
            ERR_INVALID_APPROVAL_SCOPE
        );
        assert_eq!(
            store
                .grant_always_allow(strict, dir.path(), "srv", "*", &ro, test_fps(),)
                .unwrap_err()
                .code,
            ERR_INVALID_APPROVAL_SCOPE
        );
    }
}
