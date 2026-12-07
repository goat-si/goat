//! Dual isolated `GROK_HOME` auth slots, zero-collision env hygiene, and read-only `ocx` detection.
//!
//! Owner decisions (Q1=A-1, Q2-Q5=A, dual-token switch):
//! - Slot A (`unified`, default): `<data_dir>/auth/grok-unified/` with isolated keychain/store
//!   namespace `goat2.provider.grok.unified.v1` for unified Grok Build / Cursor DPoP login via
//!   official `grok login`.
//! - Slot B (`legacy-sub`, toggled ON by "Use legacy Grok subscription"):
//!   `<data_dir>/auth/grok-legacy-sub/` with isolated keychain/store namespace
//!   `goat2.provider.grok.legacy-sub.v1` for legacy xAI Grok subscription login via official
//!   `grok login` (with optional binary pin override for `grok 1.0.96 [stable]` if needed).
//! - Zero shared-refresh / zero collision with `ocx` and terminal `~/.grok`: GOAT 2 NEVER
//!   reads/writes/refreshes `~/.grok/auth.json`, `~/.grok/config.toml` (`# >>> opencodex managed
//!   block >>>`), `~/.opencodex/*`, or `opencodex.*` keychains.
//! - Child process env scrubbing removes `OCX_*`, `OPENCODEX_*`, inherited `GROK_HOME`,
//!   `GROK_AUTH_PATH`, and accidental proxy base-URL overrides, then pins `GROK_HOME` and
//!   `GROK_AUTH_PATH` last to the active slot's isolated directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::flavor::LaunchCommand;

/// Isolated keychain / credential store namespace for Slot A (unified Grok Build / Cursor).
pub const GROK_UNIFIED_KEYCHAIN_NAMESPACE: &str = "goat2.provider.grok.unified.v1";
/// Isolated keychain / credential store namespace for Slot B (legacy Grok subscription).
pub const GROK_LEGACY_SUB_KEYCHAIN_NAMESPACE: &str = "goat2.provider.grok.legacy-sub.v1";

pub const GROK_HOME_ENV: &str = "GROK_HOME";
pub const GROK_AUTH_PATH_ENV: &str = "GROK_AUTH_PATH";
pub const GROK_SLOT_NAMESPACE_ENV: &str = "GOAT2_GROK_AUTH_NAMESPACE";
pub const GROK_PRIVATE_INFERENCE_ENV: &str = "GROK_PRIVATE_INFERENCE";
pub const GROK_PRIVATE_ENDPOINT_ENV: &str = "GROK_PRIVATE_INFERENCE_ENDPOINT";

/// Wildcard prefixes scrubbed from every Grok child process so shell `ocx` variables never leak.
pub const SCRUBBED_ENV_PREFIXES: &[&str] = &["OCX_*", "OPENCODEX_*"];

/// Exact environment variable names scrubbed from inherited env before pinning the active slot.
pub const SCRUBBED_ENV_NAMES: &[&str] = &[
    GROK_HOME_ENV,
    GROK_AUTH_PATH_ENV,
    "GROK_CLI_CHAT_PROXY_BASE_URL",
    "GROK_MODELS_BASE_URL",
    "GROK_XAI_API_BASE_URL",
    "CURSOR_API_BASE_URL",
];

const UNIFIED_SLOT_DIR: &str = "grok-unified";
const LEGACY_SUB_SLOT_DIR: &str = "grok-legacy-sub";
const SLOT_AUTH_FILE: &str = "auth.json";
const SLOT_RECORD_FILE: &str = "slot-state.json";

/// Active Grok authentication slot. Both slots persist simultaneously in isolated directories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GrokAuthSlot {
    /// Slot A (default): unified Grok Build / Cursor DPoP session.
    #[default]
    Unified,
    /// Slot B: legacy xAI Grok subscription session (`cli-chat-proxy` via official `grok` CLI).
    LegacySub,
}

impl GrokAuthSlot {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Unified => "unified",
            Self::LegacySub => "legacy-sub",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim() {
            "unified" | "grok-unified" => Some(Self::Unified),
            "legacy-sub" | "grok-legacy-sub" | "legacy_sub" => Some(Self::LegacySub),
            _ => None,
        }
    }

    pub const fn dir_name(self) -> &'static str {
        match self {
            Self::Unified => UNIFIED_SLOT_DIR,
            Self::LegacySub => LEGACY_SUB_SLOT_DIR,
        }
    }

    pub const fn keychain_namespace(self) -> &'static str {
        match self {
            Self::Unified => GROK_UNIFIED_KEYCHAIN_NAMESPACE,
            Self::LegacySub => GROK_LEGACY_SUB_KEYCHAIN_NAMESPACE,
        }
    }

    pub const fn auth_type(self) -> &'static str {
        match self {
            Self::Unified => "grok_unified",
            Self::LegacySub => "grok_legacy_sub",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Unified => "Grok Build (Unified)",
            Self::LegacySub => "Legacy Grok Subscription",
        }
    }
}

/// Live per-instance Grok slot & Private Inference configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GrokSlotConfig {
    pub active_slot: GrokAuthSlot,
    /// Optional binary override used when `active_slot == GrokAuthSlot::LegacySub`
    /// (e.g. pinned `grok 1.0.96 [stable]`).
    pub legacy_binary_path: Option<PathBuf>,
    /// When true, Private Inference / Bedrock mode is active and external-vendor MCP servers
    /// are fail-closed rejected.
    pub private_inference: bool,
    /// Optional Private Inference / Bedrock base URL.
    pub private_inference_endpoint: Option<String>,
    /// Optional read-only opt-in to surface/connect a running loopback `ocx` proxy.
    pub ocx_passthrough: bool,
    /// Monotonic generation bumped on slot switches so idle sessions recycle cleanly while
    /// in-flight turns stay pinned to the slot they started on.
    pub slot_generation: u64,
}

/// Callback resolving the latest [GrokSlotConfig] for an instance id without restarting the host.
pub type GrokSlotResolver = Arc<dyn Fn(&str) -> Option<GrokSlotConfig> + Send + Sync>;

/// Persisted metadata stored inside a slot's isolated `GROK_HOME` (`slot-state.json`, 0600).
/// Never stores raw secrets or refresh tokens from `~/.grok` or `~/.opencodex`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrokSlotRecord {
    pub slot: GrokAuthSlot,
    pub namespace: String,
    pub signed_in: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

/// Independent status for one isolated slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotAuthStatus {
    pub slot: GrokAuthSlot,
    pub namespace: &'static str,
    pub grok_home: PathBuf,
    pub auth_path: PathBuf,
    pub signed_in: bool,
    pub has_auth_file: bool,
    pub account_label: Option<String>,
    pub account_email: Option<String>,
}

/// Independent status for both persisted slots at once (zero re-login on switch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DualSlotStatus {
    pub unified: SlotAuthStatus,
    pub legacy_sub: SlotAuthStatus,
}

impl DualSlotStatus {
    pub fn for_slot(&self, slot: GrokAuthSlot) -> &SlotAuthStatus {
        match slot {
            GrokAuthSlot::Unified => &self.unified,
            GrokAuthSlot::LegacySub => &self.legacy_sub,
        }
    }
}

/// Manages GOAT 2's isolated dual `GROK_HOME` directories under `<data_dir>/auth/`.
///
/// Default instance (`"grok"`):
/// - Slot A: `<data_dir>/auth/grok-unified/`
/// - Slot B: `<data_dir>/auth/grok-legacy-sub/`
///
/// Additional accounts (`"grok-2"`, etc.):
/// - Slot A: `<data_dir>/auth/grok-unified/<sha256(instance_id)>/`
/// - Slot B: `<data_dir>/auth/grok-legacy-sub/<sha256(instance_id)>/`
#[derive(Debug, Clone)]
pub struct GrokSlotStore {
    auth_root: PathBuf,
}

impl GrokSlotStore {
    /// Create a store rooted at `<data_dir>/auth`.
    pub fn under_data_dir(data_dir: &Path) -> Self {
        Self {
            auth_root: data_dir.join("auth"),
        }
    }

    /// Create a store directly rooted at `auth_root` (e.g. `<data_dir>/auth`).
    pub fn new(auth_root: PathBuf) -> Self {
        Self { auth_root }
    }

    pub fn auth_root(&self) -> &Path {
        &self.auth_root
    }

    /// Isolated `GROK_HOME` for `(slot, instance_id)`. Never points at `~/.grok` or `~/.opencodex`.
    pub fn slot_home(&self, slot: GrokAuthSlot, instance_id: &str) -> PathBuf {
        let base = self.auth_root.join(slot.dir_name());
        let trimmed = instance_id.trim();
        if trimmed.is_empty() || trimmed == "grok" || trimmed == "probe" {
            base
        } else {
            let digest: String = Sha256::digest(trimmed.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            base.join(digest)
        }
    }

    /// Isolated `GROK_AUTH_PATH` (`<slot_home>/auth.json`) for `(slot, instance_id)`.
    pub fn slot_auth_path(&self, slot: GrokAuthSlot, instance_id: &str) -> PathBuf {
        self.slot_home(slot, instance_id).join(SLOT_AUTH_FILE)
    }

    /// Path to GOAT 2's non-secret slot metadata marker inside the slot's isolated home.
    pub fn slot_record_path(&self, slot: GrokAuthSlot, instance_id: &str) -> PathBuf {
        self.slot_home(slot, instance_id).join(SLOT_RECORD_FILE)
    }

    fn slot_ancestors(&self, slot: GrokAuthSlot, instance_id: &str) -> Vec<PathBuf> {
        let slot_root = self.auth_root.join(slot.dir_name());
        let leaf = self.slot_home(slot, instance_id);
        let mut out = vec![self.auth_root.clone(), slot_root.clone()];
        if leaf != slot_root {
            out.push(leaf);
        }
        out
    }

    /// Verify that EVERY directory ancestor (`auth_root`, `slot_root`, and `slot_home`) is a real
    /// non-symlink directory (or absent when `require_exist == false`). Prevents symlink traversal
    /// on both default (`"grok"`) and non-default (`"grok-2"`) instances.
    pub fn verify_ancestors_no_symlink(
        &self,
        slot: GrokAuthSlot,
        instance_id: &str,
        require_exist: bool,
    ) -> std::io::Result<()> {
        for dir in self.slot_ancestors(slot, instance_id) {
            match std::fs::symlink_metadata(&dir) {
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                    return Err(std::io::Error::other(
                        "Grok auth slot directory ancestor must be a real directory, not a symlink",
                    ));
                }
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    if require_exist {
                        return Err(err);
                    }
                }
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    /// Ensure the slot's isolated `GROK_HOME` directory exists with mode `0700` on Unix.
    /// Rejects symlinks at `auth_root`, the slot base dir, or the leaf dir so credentials can
    /// never be redirected into `~/.grok` or `~/.opencodex`.
    pub fn ensure_slot_home(
        &self,
        slot: GrokAuthSlot,
        instance_id: &str,
    ) -> std::io::Result<PathBuf> {
        self.verify_ancestors_no_symlink(slot, instance_id, false)?;
        create_private_dir(&self.auth_root)?;
        let slot_root = self.auth_root.join(slot.dir_name());
        create_private_dir(&slot_root)?;
        let dir = self.slot_home(slot, instance_id);
        if dir != slot_root {
            create_private_dir(&dir)?;
        }
        self.verify_ancestors_no_symlink(slot, instance_id, true)?;
        // What the slot home already holds (Grok's auth.json from before owner-only ACLs on
        // Windows, R-FP-5) is made this user's alone too; every launch and sign-in passes here.
        goat2_engine_api::private_fs::secure_existing_tree(&dir)?;
        Ok(dir)
    }

    /// Atomically persist slot sign-in metadata (mode `0600`) inside the slot's isolated home.
    /// Writing to Slot A never touches Slot B, and vice versa.
    pub fn save_slot_record(
        &self,
        slot: GrokAuthSlot,
        instance_id: &str,
        account_label: Option<String>,
        account_email: Option<String>,
    ) -> std::io::Result<GrokSlotRecord> {
        let _ = self.ensure_slot_home(slot, instance_id)?;
        let record = GrokSlotRecord {
            slot,
            namespace: slot.keychain_namespace().to_owned(),
            signed_in: true,
            account_label: non_blank(account_label),
            account_email: non_blank(account_email),
            updated_at: Some(crate::items::rfc3339_ms(crate::items::now_ms())),
        };
        let path = self.slot_record_path(slot, instance_id);
        let bytes = serde_json::to_vec_pretty(&record).map_err(std::io::Error::other)?;
        write_private_atomic(&path, &bytes)?;
        Ok(record)
    }

    /// Remove persisted sign-in artifacts for ONE slot only (leaving the other slot intact).
    /// Refuses to follow symlinks on ANY ancestor (`auth_root`, `slot_root`, `slot_home`) or file.
    pub fn clear_slot(&self, slot: GrokAuthSlot, instance_id: &str) -> std::io::Result<()> {
        self.verify_ancestors_no_symlink(slot, instance_id, false)?;
        for path in [
            self.slot_record_path(slot, instance_id),
            self.slot_auth_path(slot, instance_id),
        ] {
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(std::io::Error::other(
                        "Grok auth slot artifact must not be a symlink",
                    ));
                }
                Ok(_) => match std::fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err),
                },
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    /// Read-only inspection of one isolated slot's sign-in status. Never refreshes tokens and
    /// never reads `~/.grok` or `~/.opencodex` (symlinks at any ancestor or leaf are ignored).
    pub fn slot_status(&self, slot: GrokAuthSlot, instance_id: &str) -> SlotAuthStatus {
        let grok_home = self.slot_home(slot, instance_id);
        let auth_path = self.slot_auth_path(slot, instance_id);
        let home_is_real = self
            .verify_ancestors_no_symlink(slot, instance_id, true)
            .is_ok();
        let record_path = self.slot_record_path(slot, instance_id);
        let record = if home_is_real
            && std::fs::symlink_metadata(&record_path)
                .ok()
                .is_some_and(|m| m.file_type().is_file() && m.len() <= 64 * 1024)
        {
            std::fs::read(record_path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<GrokSlotRecord>(&bytes).ok())
                .filter(|rec| rec.slot == slot && rec.namespace == slot.keychain_namespace())
        } else {
            None
        };
        let auth_file_info = if home_is_real {
            read_isolated_auth_file_summary(&auth_path)
        } else {
            None
        };
        let has_auth_file = auth_file_info.is_some();
        let signed_in =
            record.as_ref().is_some_and(|rec| rec.signed_in) || auth_file_info.is_some();
        let account_email = record
            .as_ref()
            .and_then(|r| r.account_email.clone())
            .or_else(|| auth_file_info.as_ref().and_then(|i| i.email.clone()));
        let account_label = record
            .as_ref()
            .and_then(|r| r.account_label.clone())
            .or_else(|| signed_in.then(|| slot.label().to_owned()));
        SlotAuthStatus {
            slot,
            namespace: slot.keychain_namespace(),
            grok_home,
            auth_path,
            signed_in,
            has_auth_file,
            account_label,
            account_email,
        }
    }

    /// Read-only status snapshot of BOTH slots simultaneously.
    pub fn dual_status(&self, instance_id: &str) -> DualSlotStatus {
        DualSlotStatus {
            unified: self.slot_status(GrokAuthSlot::Unified, instance_id),
            legacy_sub: self.slot_status(GrokAuthSlot::LegacySub, instance_id),
        }
    }
}

#[derive(Debug, Clone)]
struct IsolatedAuthSummary {
    email: Option<String>,
}

/// Strictly read-only, non-secret presence check on GOAT 2's own isolated `auth.json`.
/// Never extracts or returns raw tokens; only confirms a non-empty JSON object or credential
/// entry exists and extracts an optional display email.
fn read_isolated_auth_file_summary(path: &Path) -> Option<IsolatedAuthSummary> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let obj = parsed.as_object()?;
    if obj.is_empty() {
        return None;
    }
    // Support both flat `{"access_token": ..., "email": ...}` and keyed
    // `{"https://auth.x.ai::...": {"key": ..., "email": ...}}` layouts written by `grok login`.
    let has_entry = obj.values().any(|v| match v {
        serde_json::Value::String(s) => !s.trim().is_empty(),
        serde_json::Value::Object(inner) => !inner.is_empty(),
        _ => false,
    });
    if !has_entry {
        return None;
    }
    let email = obj
        .get("email")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            obj.values().find_map(|v| {
                v.as_object()?
                    .get("email")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
        });
    Some(IsolatedAuthSummary { email })
}

/// Returns true if an environment variable name must be scrubbed for zero-collision Grok isolation.
pub fn is_scrubbed_grok_env_key(name: &str) -> bool {
    name.starts_with("OCX_") || name.starts_with("OPENCODEX_") || SCRUBBED_ENV_NAMES.contains(&name)
}

/// Scrub `OCX_*`, `OPENCODEX_*`, inherited `GROK_HOME`, `GROK_AUTH_PATH`, and proxy overrides from
/// a [LaunchCommand], then pin officially documented `GROK_HOME` (and the isolated slot namespace)
/// last so inherited `GROK_AUTH_PATH` or shell overrides can never redirect credentials.
pub fn scrub_and_pin_launch_command(
    command: &mut LaunchCommand,
    active_home: &Path,
    config: &GrokSlotConfig,
) {
    for prefix in SCRUBBED_ENV_PREFIXES {
        if !command.env_remove.iter().any(|entry| entry == prefix) {
            command.env_remove.push((*prefix).to_owned());
        }
    }
    for name in SCRUBBED_ENV_NAMES {
        if !command.env_remove.iter().any(|entry| entry == name) {
            command.env_remove.push((*name).to_owned());
        }
    }
    command.env.retain(|(name, _)| {
        !is_scrubbed_grok_env_key(name)
            && name != GROK_SLOT_NAMESPACE_ENV
            && name != GROK_PRIVATE_INFERENCE_ENV
            && name != GROK_PRIVATE_ENDPOINT_ENV
    });
    command.env.push((
        GROK_HOME_ENV.to_owned(),
        active_home.to_string_lossy().into_owned(),
    ));
    command.env.push((
        GROK_SLOT_NAMESPACE_ENV.to_owned(),
        config.active_slot.keychain_namespace().to_owned(),
    ));
    if config.private_inference {
        command
            .env
            .push((GROK_PRIVATE_INFERENCE_ENV.to_owned(), "1".to_owned()));
        if let Some(endpoint) = config
            .private_inference_endpoint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            command
                .env
                .push((GROK_PRIVATE_ENDPOINT_ENV.to_owned(), endpoint.to_owned()));
        }
    }
}

/// Scrub `OCX_*`, `OPENCODEX_*`, inherited `GROK_HOME`, `GROK_AUTH_PATH`, and proxy overrides from
/// a child environment map (used by CLI probes and `grok login` subprocesses), then pin the active
/// slot's isolated `GROK_HOME`.
pub fn scrub_and_pin_env_map(
    env: &mut BTreeMap<String, String>,
    active_home: &Path,
    config: &GrokSlotConfig,
) {
    env.retain(|name, _| !is_scrubbed_grok_env_key(name));
    env.insert(
        GROK_HOME_ENV.to_owned(),
        active_home.to_string_lossy().into_owned(),
    );
    env.insert(
        GROK_SLOT_NAMESPACE_ENV.to_owned(),
        config.active_slot.keychain_namespace().to_owned(),
    );
    if config.private_inference {
        env.insert(GROK_PRIVATE_INFERENCE_ENV.to_owned(), "1".to_owned());
        if let Some(endpoint) = config
            .private_inference_endpoint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            env.insert(GROK_PRIVATE_ENDPOINT_ENV.to_owned(), endpoint.to_owned());
        }
    } else {
        env.remove(GROK_PRIVATE_INFERENCE_ENV);
        env.remove(GROK_PRIVATE_ENDPOINT_ENV);
    }
}

/// Read-only status of a locally running `ocx` proxy detected via `$OPENCODEX_HOME/runtime-port.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcxRuntimeStatus {
    pub port: u16,
    pub base_url: String,
    pub read_only: bool,
}

#[derive(Deserialize)]
struct OcxRuntimePortFile {
    port: Option<u16>,
    host: Option<String>,
}

/// Strictly read-only probe of `$OPENCODEX_HOME/runtime-port.json` (default `~/.opencodex/runtime-port.json`).
///
/// NEVER reads or writes `auth.json`, `config.json`, `ocx.pid`, locks, or `~/.grok/config.toml`.
/// Only accepts loopback bindings (`127.0.0.1` / `localhost` / `::1`) and a valid non-zero port.
pub fn probe_running_ocx(opencodex_home: Option<&Path>) -> Option<OcxRuntimeStatus> {
    let dir = match opencodex_home {
        Some(path) => path.to_path_buf(),
        None => resolve_default_opencodex_home()?,
    };
    let dir_meta = std::fs::symlink_metadata(&dir).ok()?;
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return None;
    }
    let runtime_port_path = dir.join("runtime-port.json");
    let meta = std::fs::symlink_metadata(&runtime_port_path).ok()?;
    if !meta.file_type().is_file() || meta.len() > 8 * 1024 {
        return None;
    }
    let raw = std::fs::read_to_string(runtime_port_path).ok()?;
    let parsed: OcxRuntimePortFile = serde_json::from_str(&raw).ok()?;
    let port = parsed.port.filter(|p| *p > 0)?;
    if let Some(host) = parsed.host.as_deref().map(str::trim)
        && !host.is_empty()
        && !matches!(host, "127.0.0.1" | "localhost" | "::1")
    {
        return None;
    }
    Some(OcxRuntimeStatus {
        port,
        base_url: format!("http://127.0.0.1:{port}/v1"),
        read_only: true,
    })
}

fn resolve_default_opencodex_home() -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("OPENCODEX_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
    {
        return Some(custom);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)?;
    Some(home.join(".opencodex"))
}

fn non_blank(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(dir)
        && (meta.file_type().is_symlink() || !meta.is_dir())
    {
        return Err(std::io::Error::other(
            "Grok auth slot directory must be a real directory, not a symlink",
        ));
    }
    // Owner-only on every platform (0700; the owner-only DACL on Windows, R-FP-5); a junction is
    // refused there before any change.
    goat2_engine_api::private_fs::create_private_dir_all(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(std::io::Error::other(
            "Grok auth slot directory must be a real directory, not a symlink",
        ));
    }
    Ok(())
}

fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension(format!(
        "json.tmp-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut file = goat2_engine_api::private_fs::create_private_file(&tmp)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    drop(file);
    std::fs::rename(&tmp, path)?;
    if let Some(parent) = path.parent() {
        let _ = std::fs::File::open(parent).and_then(|dir| dir.sync_all());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-FP-5: slot homes and their sign-in record are this user's alone on every platform
    /// (the DACL on Windows, where a mode secures nothing).
    #[test]
    fn slot_homes_and_records_are_private() {
        use goat2_engine_api::private_fs::is_private;
        let root = tempfile::tempdir().unwrap();
        let store = GrokSlotStore::under_data_dir(&root.path().join("goat2-data"));
        for slot in [GrokAuthSlot::Unified, GrokAuthSlot::LegacySub] {
            store
                .save_slot_record(slot, "inst-1", Some("label".into()), None)
                .unwrap();
            assert!(is_private(store.auth_root()).unwrap());
            assert!(is_private(&store.slot_home(slot, "inst-1")).unwrap());
            assert!(is_private(&store.slot_record_path(slot, "inst-1")).unwrap());
        }
    }

    /// R-FP-5: a link planted in a slot home (where someone else could write before owner-only
    /// ACLs) fails the launch, so Grok is never pointed through it.
    #[cfg(windows)]
    #[test]
    fn a_link_in_a_slot_home_fails_closed_on_windows() {
        let root = tempfile::tempdir().unwrap();
        let store = GrokSlotStore::under_data_dir(&root.path().join("goat2-data"));
        let home = store
            .ensure_slot_home(GrokAuthSlot::Unified, "inst-1")
            .unwrap();
        let outside = root.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(home.join("planted"))
            .arg(&outside)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed");
        assert!(
            store
                .ensure_slot_home(GrokAuthSlot::Unified, "inst-1")
                .is_err()
        );
    }

    /// R-FP-5 migration: Grok's auth.json in a slot home from before owner-only ACLs on Windows
    /// (inheriting an entry letting Everyone read) is made this user's alone on the next launch.
    #[cfg(windows)]
    #[test]
    fn an_older_readable_slot_auth_file_is_made_private() {
        use goat2_engine_api::private_fs::is_private;
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("goat2-data");
        std::fs::create_dir(&data).unwrap();
        let out = std::process::Command::new("icacls")
            .arg(&data)
            .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let store = GrokSlotStore::under_data_dir(&data);
        let home = store.slot_home(GrokAuthSlot::Unified, "inst-1");
        std::fs::create_dir_all(&home).unwrap();
        let auth = store.slot_auth_path(GrokAuthSlot::Unified, "inst-1");
        std::fs::write(&auth, r#"{"access_token":"t"}"#).unwrap();
        assert!(!is_private(&auth).unwrap());
        store
            .ensure_slot_home(GrokAuthSlot::Unified, "inst-1")
            .unwrap();
        assert!(is_private(&home).unwrap());
        assert!(is_private(&auth).unwrap());
    }

    #[test]
    fn dual_slots_persist_independently_with_zero_touch_on_user_grok_and_opencodex() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("goat2-data");
        let fake_home = root.path().join("user-home");
        let user_grok = fake_home.join(".grok");
        let user_ocx = fake_home.join(".opencodex");
        std::fs::create_dir_all(&user_grok).unwrap();
        std::fs::create_dir_all(&user_ocx).unwrap();

        let original_grok_auth =
            r#"{"https://auth.x.ai::user":{"key":"terminal-tok","refresh_token":"terminal-rt"}}"#;
        let original_grok_config = "# >>> opencodex managed block — do not edit >>>\n[model_providers.opencodex]\nbase_url = \"http://127.0.0.1:10100/v1\"\n# <<< opencodex managed block <<<\n";
        let original_ocx_auth = r#"{"xai":{"refresh_token":"ocx-rt"}}"#;
        std::fs::write(user_grok.join("auth.json"), original_grok_auth).unwrap();
        std::fs::write(user_grok.join("config.toml"), original_grok_config).unwrap();
        std::fs::write(user_ocx.join("auth.json"), original_ocx_auth).unwrap();

        let store = GrokSlotStore::under_data_dir(&data_dir);
        assert_eq!(
            store.slot_home(GrokAuthSlot::Unified, "grok"),
            data_dir.join("auth").join("grok-unified")
        );
        assert_eq!(
            store.slot_home(GrokAuthSlot::LegacySub, "grok"),
            data_dir.join("auth").join("grok-legacy-sub")
        );
        assert_eq!(
            GrokAuthSlot::Unified.keychain_namespace(),
            "goat2.provider.grok.unified.v1"
        );
        assert_eq!(
            GrokAuthSlot::LegacySub.keychain_namespace(),
            "goat2.provider.grok.legacy-sub.v1"
        );

        // Persist credentials in BOTH slots simultaneously.
        store
            .save_slot_record(
                GrokAuthSlot::Unified,
                "grok",
                Some("Unified Plan".into()),
                Some("unified@example.com".into()),
            )
            .unwrap();
        std::fs::write(
            store.slot_auth_path(GrokAuthSlot::Unified, "grok"),
            r#"{"access_token":"slot-a-tok","email":"unified@example.com"}"#,
        )
        .unwrap();

        store
            .save_slot_record(
                GrokAuthSlot::LegacySub,
                "grok",
                Some("Legacy Grok Sub".into()),
                Some("legacy@example.com".into()),
            )
            .unwrap();
        std::fs::write(
            store.slot_auth_path(GrokAuthSlot::LegacySub, "grok"),
            r#"{"https://auth.x.ai::legacy":{"key":"slot-b-tok","email":"legacy@example.com"}}"#,
        )
        .unwrap();

        let both = store.dual_status("grok");
        assert!(both.unified.signed_in && both.unified.has_auth_file);
        assert!(both.legacy_sub.signed_in && both.legacy_sub.has_auth_file);
        assert_eq!(
            both.unified.account_email.as_deref(),
            Some("unified@example.com")
        );
        assert_eq!(
            both.legacy_sub.account_email.as_deref(),
            Some("legacy@example.com")
        );
        assert_ne!(both.unified.grok_home, both.legacy_sub.grok_home);
        assert_ne!(both.unified.namespace, both.legacy_sub.namespace);

        // Clearing Slot B leaves Slot A completely intact.
        store.clear_slot(GrokAuthSlot::LegacySub, "grok").unwrap();
        let after_clear = store.dual_status("grok");
        assert!(after_clear.unified.signed_in);
        assert!(!after_clear.legacy_sub.signed_in);

        // User's ~/.grok and ~/.opencodex remain byte-for-byte untouched.
        assert_eq!(
            std::fs::read_to_string(user_grok.join("auth.json")).unwrap(),
            original_grok_auth
        );
        assert_eq!(
            std::fs::read_to_string(user_grok.join("config.toml")).unwrap(),
            original_grok_config
        );
        assert_eq!(
            std::fs::read_to_string(user_ocx.join("auth.json")).unwrap(),
            original_ocx_auth
        );
    }

    #[test]
    fn env_scrubbing_removes_ocx_opencodex_and_pins_isolated_slot_home() {
        let dir = tempfile::tempdir().unwrap();
        let store = GrokSlotStore::under_data_dir(dir.path());
        let cfg = GrokSlotConfig {
            active_slot: GrokAuthSlot::LegacySub,
            private_inference: false,
            ..Default::default()
        };
        let slot_home = store.slot_home(cfg.active_slot, "grok");

        let mut cmd = LaunchCommand::new("grok", ["agent", "stdio"])
            .env("OCX_CFG", "/home/user/.opencodex/config.json")
            .env("OCX_API_TOKEN_FILE", "/secret")
            .env("OPENCODEX_HOME", "/home/user/.opencodex")
            .env("OPENCODEX_API_AUTH_TOKEN", "ocx-secret")
            .env("GROK_HOME", "/home/user/.grok")
            .env("GROK_AUTH_PATH", "/home/user/.grok/auth.json")
            .env("GROK_CLI_CHAT_PROXY_BASE_URL", "http://127.0.0.1:10100/v1")
            .env("CURSOR_API_BASE_URL", "https://hijack.example")
            .env("KEEP_ME", "ok");

        scrub_and_pin_launch_command(&mut cmd, &slot_home, &cfg);

        assert!(cmd.env_remove.contains(&"OCX_*".to_owned()));
        assert!(cmd.env_remove.contains(&"OPENCODEX_*".to_owned()));
        assert!(cmd.env_remove.contains(&"GROK_HOME".to_owned()));
        assert!(cmd.env_remove.contains(&"GROK_AUTH_PATH".to_owned()));
        assert!(!cmd.env.iter().any(|(k, _)| k.starts_with("OCX_")));
        assert!(!cmd.env.iter().any(|(k, _)| k.starts_with("OPENCODEX_")));
        assert!(!cmd.env.iter().any(|(k, _)| k == "GROK_AUTH_PATH"));
        assert!(!cmd.env.iter().any(|(k, _)| k == "CURSOR_API_BASE_URL"));
        assert!(
            !cmd.env
                .iter()
                .any(|(k, _)| k == "GROK_CLI_CHAT_PROXY_BASE_URL")
        );
        assert!(cmd.env.contains(&("KEEP_ME".to_owned(), "ok".to_owned())));
        assert!(cmd.env.contains(&(
            "GROK_HOME".to_owned(),
            slot_home.to_string_lossy().into_owned()
        )));
        assert!(cmd.env.contains(&(
            GROK_SLOT_NAMESPACE_ENV.to_owned(),
            GROK_LEGACY_SUB_KEYCHAIN_NAMESPACE.to_owned()
        )));

        // Map variant for probes / `grok login` matches identical invariants.
        let mut map = BTreeMap::from([
            ("OCX_SERVICE".to_owned(), "1".to_owned()),
            ("OPENCODEX_ADMIN_AUTH_TOKEN".to_owned(), "secret".to_owned()),
            ("GROK_HOME".to_owned(), "/home/user/.grok".to_owned()),
            (
                "GROK_AUTH_PATH".to_owned(),
                "/home/user/.grok/auth.json".to_owned(),
            ),
            ("PATH".to_owned(), "/usr/bin".to_owned()),
        ]);
        scrub_and_pin_env_map(&mut map, &slot_home, &cfg);
        assert!(!map.contains_key("OCX_SERVICE"));
        assert!(!map.contains_key("OPENCODEX_ADMIN_AUTH_TOKEN"));
        assert!(!map.contains_key("GROK_AUTH_PATH"));
        assert_eq!(
            map.get("GROK_HOME").map(String::as_str),
            Some(slot_home.to_string_lossy().as_ref())
        );
        assert_eq!(map.get("PATH").map(String::as_str), Some("/usr/bin"));
    }

    #[test]
    fn read_only_ocx_probe_detects_loopback_port_and_refuses_non_loopback() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(probe_running_ocx(Some(dir.path())), None);

        std::fs::write(
            dir.path().join("runtime-port.json"),
            r#"{"port":10100,"host":"127.0.0.1"}"#,
        )
        .unwrap();
        let detected = probe_running_ocx(Some(dir.path())).expect("loopback ocx");
        assert_eq!(detected.port, 10100);
        assert_eq!(detected.base_url, "http://127.0.0.1:10100/v1");
        assert!(detected.read_only);

        // Non-loopback host is ignored for safety.
        std::fs::write(
            dir.path().join("runtime-port.json"),
            r#"{"port":10100,"host":"0.0.0.0"}"#,
        )
        .unwrap();
        assert_eq!(probe_running_ocx(Some(dir.path())), None);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_slot_dir_or_auth_file_is_refused() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("goat2-data");
        let external_grok = root.path().join("user-grok");
        std::fs::create_dir_all(&external_grok).unwrap();
        std::fs::write(
            external_grok.join("auth.json"),
            r#"{"access_token":"external-tok","email":"ext@example.com"}"#,
        )
        .unwrap();

        let store = GrokSlotStore::under_data_dir(&data_dir);
        std::fs::create_dir_all(store.auth_root()).unwrap();
        symlink(
            &external_grok,
            store.slot_home(GrokAuthSlot::Unified, "grok"),
        )
        .unwrap();

        assert!(
            store
                .ensure_slot_home(GrokAuthSlot::Unified, "grok")
                .is_err(),
            "symlinked slot directory must be refused"
        );
        assert!(
            !store.slot_status(GrokAuthSlot::Unified, "grok").signed_in,
            "symlinked slot directory must never read external ~/.grok/auth.json"
        );

        // A real slot dir with a symlinked auth.json must also ignore the symlink.
        store
            .ensure_slot_home(GrokAuthSlot::LegacySub, "grok")
            .unwrap();
        symlink(
            external_grok.join("auth.json"),
            store.slot_auth_path(GrokAuthSlot::LegacySub, "grok"),
        )
        .unwrap();
        assert!(
            !store.slot_status(GrokAuthSlot::LegacySub, "grok").signed_in,
            "symlinked auth.json must be ignored"
        );

        // Parent-symlink traversal check for non-default instance (`"grok-2"`):
        // `<data_dir>/auth/grok-unified` is a symlink to `external_grok`, so a nested
        // `<sha256("grok-2")>/auth.json` inside `external_grok` must NEVER be read or deleted!
        let hash_of_grok_2: String = Sha256::digest(b"grok-2")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let nested_external = external_grok.join(&hash_of_grok_2);
        std::fs::create_dir_all(&nested_external).unwrap();
        let sentinel = nested_external.join("auth.json");
        std::fs::write(&sentinel, r#"{"access_token":"outside-tok"}"#).unwrap();

        assert!(
            !store.slot_status(GrokAuthSlot::Unified, "grok-2").signed_in,
            "symlinked slot_root must block slot_status on non-default instance"
        );
        assert!(
            store.clear_slot(GrokAuthSlot::Unified, "grok-2").is_err(),
            "symlinked slot_root must fail closed in clear_slot"
        );
        assert!(
            sentinel.exists(),
            "clear_slot must never delete files through a symlinked ancestor"
        );

        // Symlinked $OPENCODEX_HOME dir must be ignored by probe_running_ocx.
        let real_ocx = root.path().join("real-ocx");
        std::fs::create_dir_all(&real_ocx).unwrap();
        std::fs::write(
            real_ocx.join("runtime-port.json"),
            r#"{"port":10100,"host":"127.0.0.1"}"#,
        )
        .unwrap();
        let link_ocx = root.path().join("link-ocx");
        symlink(&real_ocx, &link_ocx).unwrap();
        assert_eq!(
            probe_running_ocx(Some(&link_ocx)),
            None,
            "symlinked OPENCODEX_HOME must be ignored"
        );
    }
}
