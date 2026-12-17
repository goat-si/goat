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

/// Provider instance `config` key turning Slot B on (`"true"` = `grok-legacy-sub`).
pub const GROK_LEGACY_SUB_CONFIG_KEY: &str = "grokLegacySub";
/// Provider instance `config` key pinning Slot B's binary (e.g. `grok 1.0.96 [stable]`).
pub const GROK_LEGACY_BINARY_PATH_CONFIG_KEY: &str = "grokLegacyBinaryPath";
/// Provider instance `config` key turning Private Inference / AWS Bedrock mode on.
pub const GROK_PRIVATE_INFERENCE_CONFIG_KEY: &str = "grokPrivateInference";
/// Provider instance `config` key holding the Private Inference / AWS Bedrock base URL.
pub const GROK_PRIVATE_ENDPOINT_CONFIG_KEY: &str = "grokPrivateEndpoint";
/// Provider instance `config` key opting into the read-only `ocx` loopback passthrough.
pub const GROK_OCX_PASSTHROUGH_CONFIG_KEY: &str = "grokOcxPassthrough";

impl GrokSlotConfig {
    /// Parse a Grok provider instance's `config` map (`provider-instances.json`). The slot
    /// generation starts at 0; the host's live config map bumps it on slot switches.
    pub fn from_instance_config(config: &BTreeMap<String, String>) -> Self {
        let flag = |key: &str| {
            config
                .get(key)
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
        };
        let text = |key: &str| config.get(key).map(|v| v.trim()).filter(|v| !v.is_empty());
        Self {
            active_slot: if flag(GROK_LEGACY_SUB_CONFIG_KEY) {
                GrokAuthSlot::LegacySub
            } else {
                GrokAuthSlot::Unified
            },
            legacy_binary_path: text(GROK_LEGACY_BINARY_PATH_CONFIG_KEY).and_then(expand_home),
            private_inference: flag(GROK_PRIVATE_INFERENCE_CONFIG_KEY),
            private_inference_endpoint: text(GROK_PRIVATE_ENDPOINT_CONFIG_KEY).map(str::to_owned),
            ocx_passthrough: flag(GROK_OCX_PASSTHROUGH_CONFIG_KEY),
            slot_generation: 0,
        }
    }
}

/// The slot config the person saved for Grok instance `instance_id` in
/// `<data_dir>/provider-instances.json`; None when the file or the instance is missing or unreadable
/// (callers then use [GrokSlotConfig::default], Slot A).
pub fn persisted_slot_config(data_dir: &Path, instance_id: &str) -> Option<GrokSlotConfig> {
    let bytes = std::fs::read(data_dir.join("provider-instances.json")).ok()?;
    let instances: Vec<serde_json::Value> = serde_json::from_slice(&bytes).ok()?;
    let instance = instances.iter().find(|entry| {
        entry.get("instanceId").and_then(serde_json::Value::as_str) == Some(instance_id)
            && entry.get("driver").and_then(serde_json::Value::as_str) == Some("grok")
    })?;
    let config: BTreeMap<String, String> = instance
        .get("config")
        .and_then(serde_json::Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    Some(GrokSlotConfig::from_instance_config(&config))
}

/// `~` and `~/...` name the person's home; anything else is taken as written.
fn expand_home(value: &str) -> Option<PathBuf> {
    if value == "~" || value.starts_with("~/") {
        let mut path = goat2_engine_api::home::home_dir()?;
        let rest = value[1..].trim_start_matches('/');
        if !rest.is_empty() {
            path.push(rest);
        }
        Some(path)
    } else {
        Some(PathBuf::from(value))
    }
}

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
    /// SHA-256 of the `auth.json` GOAT 2's own xAI sign-in wrote: that file, and no replacement,
    /// is the slot's xAI sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xai_credential_sha256: Option<String>,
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
    /// The slot's `auth.json` holds an xAI account sign-in (issuer `https://auth.x.ai`, OIDC).
    pub xai_signed_in: bool,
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
        self.write_slot_record(slot, instance_id, account_label, account_email, None)
    }

    /// [Self::save_slot_record] for GOAT 2's own xAI sign-in, bound to the `auth.json` bytes it wrote.
    pub fn save_xai_slot_record(
        &self,
        slot: GrokAuthSlot,
        instance_id: &str,
        account_label: Option<String>,
        account_email: Option<String>,
        auth_file: &[u8],
    ) -> std::io::Result<GrokSlotRecord> {
        let digest = Some(sha256_hex(auth_file));
        self.write_slot_record(slot, instance_id, account_label, account_email, digest)
    }

    fn write_slot_record(
        &self,
        slot: GrokAuthSlot,
        instance_id: &str,
        account_label: Option<String>,
        account_email: Option<String>,
        xai_credential_sha256: Option<String>,
    ) -> std::io::Result<GrokSlotRecord> {
        let _ = self.ensure_slot_home(slot, instance_id)?;
        let record = GrokSlotRecord {
            slot,
            namespace: slot.keychain_namespace().to_owned(),
            signed_in: true,
            account_label: non_blank(account_label),
            account_email: non_blank(account_email),
            updated_at: Some(crate::items::rfc3339_ms(crate::items::now_ms())),
            xai_credential_sha256,
        };
        let path = self.slot_record_path(slot, instance_id);
        let bytes = serde_json::to_vec_pretty(&record).map_err(std::io::Error::other)?;
        write_private_atomic(&path, &bytes)?;
        Ok(record)
    }

    /// Atomically write the slot's isolated `auth.json` (mode `0600`) with credentials GOAT 2's own
    /// sign-in obtained. Refuses a symlinked file or ancestor, so nothing lands outside the slot.
    pub fn save_slot_auth_file(
        &self,
        slot: GrokAuthSlot,
        instance_id: &str,
        bytes: &[u8],
    ) -> std::io::Result<()> {
        let _ = self.ensure_slot_home(slot, instance_id)?;
        let path = self.slot_auth_path(slot, instance_id);
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(std::io::Error::other(
                "Grok auth slot artifact must not be a symlink",
            ));
        }
        write_private_atomic(&path, bytes)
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
        // Only the very file GOAT 2's own xAI flow wrote and recorded, with an access token in date.
        let xai_signed_in = auth_file_info.as_ref().is_some_and(|info| {
            info.xai_signed_in
                && record
                    .as_ref()
                    .and_then(|r| r.xai_credential_sha256.as_deref())
                    .is_some_and(|recorded| recorded == info.sha256)
        });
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
            xai_signed_in,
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
    xai_signed_in: bool,
    /// SHA-256 of the file's bytes as read.
    sha256: String,
}

/// Strictly read-only, non-secret presence check on GOAT 2's own isolated `auth.json`.
/// Never extracts or returns raw tokens; only confirms a non-empty JSON object or credential
/// entry exists and extracts an optional display email.
fn read_isolated_auth_file_summary(path: &Path) -> Option<IsolatedAuthSummary> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let sha256 = sha256_hex(&bytes);
    let raw = String::from_utf8(bytes).ok()?;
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
    let xai_signed_in = obj
        .get(&super::grok_xai_oauth::xai_auth_key())
        .and_then(serde_json::Value::as_object)
        .is_some_and(|entry| {
            entry.get("auth_mode").and_then(serde_json::Value::as_str) == Some("oidc")
                && entry
                    .get("key")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|key| !key.trim().is_empty())
                && entry
                    .get("expires_at")
                    .and_then(serde_json::Value::as_str)
                    .and_then(goat2_engine_api::time::parse_rfc3339_ms)
                    .is_some_and(|expires| expires > crate::items::now_ms())
        });
    Some(IsolatedAuthSummary {
        email,
        xai_signed_in,
        sha256,
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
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
    if let Err(err) = std::fs::rename(&tmp, path) {
        // The temporary copy holds the same credentials: it never outlives a failed write.
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::File::open(parent).and_then(|dir| dir.sync_all());
    }
    Ok(())
}

#[cfg(test)]
#[path = "grok_slots_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "grok_slots_acl_tests.rs"]
mod acl_tests;
