//! Saved sidecar slot settings: one `<dataDir>/sidecars/<slot_id>.json` manifest per slot
//! (owner-only `0600`, atomic rename, unknown fields refused). A manifest never holds the bearer
//! token: it names the token's secret store entry (`secret_ref`).

use std::path::{Path, PathBuf};

use goat2_contracts::{
    BotId, RuntimeMode, SidecarBackpressurePolicy, SidecarSlotInput, SidecarSlotSettings,
};
use serde::{Deserialize, Serialize};

use super::gate::is_clean_id;
use crate::sidecar::config::{ValidatedLoopbackEndpoint, validate_request_path};

pub const MANIFEST_VERSION: u32 = 1;
pub const MAX_ALLOWED_SENDERS: usize = 500;
const MAX_DISPLAY_NAME_CHARS: usize = 128;

/// One saved sidecar slot. `deny_unknown_fields`: a manifest with a field this host does not know
/// (for example a token pasted in by hand) fails to load instead of being half-read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SidecarSlotManifest {
    pub version: u32,
    pub slot_id: String,
    pub display_name: String,
    pub base_url: String,
    /// Secret store reference of the bearer token: `sidecar:<slot_id>:bearer`.
    pub secret_ref: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_bot_id: Option<BotId>,
    #[serde(default = "goat2_contracts::default_unlinked_runtime_mode_ceiling")]
    pub effective_runtime_mode: RuntimeMode,
    #[serde(default)]
    pub allowed_sender_ids: Vec<String>,
    #[serde(default)]
    pub open_dm: bool,
    #[serde(default)]
    pub allow_attachments: bool,
    pub backpressure_policy: SidecarBackpressurePolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbound_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shutdown_path: Option<String>,
    /// Non-secret revision of the bearer token these settings were saved with (32 lowercase hex
    /// characters, new on every token change). The stored token carries the same value and is used
    /// only with a manifest naming it, so settings never run with a token saved for other ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_revision: Option<String>,
}

impl SidecarSlotManifest {
    /// Builds the manifest an upsert asks for: `input` over `existing` (or the defaults).
    pub fn merged(input: &SidecarSlotInput, existing: Option<&Self>) -> Result<Self, String> {
        let keep = |new: &Option<String>, old: Option<&Option<String>>| match new {
            Some(p) if p.trim().is_empty() => None,
            Some(p) => Some(p.trim().to_owned()),
            None => old.cloned().flatten(),
        };
        let manifest = Self {
            version: MANIFEST_VERSION,
            slot_id: input.slot_id.trim().to_owned(),
            display_name: input.display_name.trim().to_owned(),
            base_url: input.base_url.trim().to_owned(),
            secret_ref: secret_ref(input.slot_id.trim()),
            enabled: input.enabled,
            target_bot_id: input
                .target_bot_id
                .clone()
                .or_else(|| existing.and_then(|e| e.target_bot_id.clone())),
            effective_runtime_mode: input
                .effective_runtime_mode
                .clone()
                .or_else(|| existing.map(|e| e.effective_runtime_mode.clone()))
                .unwrap_or_else(goat2_contracts::default_unlinked_runtime_mode_ceiling),
            allowed_sender_ids: match &input.allowed_sender_ids {
                Some(ids) => normalize_sender_ids(ids)?,
                None => existing
                    .map(|e| e.allowed_sender_ids.clone())
                    .unwrap_or_default(),
            },
            open_dm: input
                .open_dm
                .or(existing.map(|e| e.open_dm))
                .unwrap_or(false),
            allow_attachments: input
                .allow_attachments
                .or(existing.map(|e| e.allow_attachments))
                .unwrap_or(false),
            backpressure_policy: input
                .backpressure_policy
                .or(existing.map(|e| e.backpressure_policy))
                .unwrap_or(SidecarBackpressurePolicy::BlockWithTimeout),
            events_path: keep(&input.events_path, existing.map(|e| &e.events_path)),
            health_path: keep(&input.health_path, existing.map(|e| &e.health_path)),
            outbound_path: keep(&input.outbound_path, existing.map(|e| &e.outbound_path)),
            shutdown_path: keep(&input.shutdown_path, existing.map(|e| &e.shutdown_path)),
            credential_revision: existing.and_then(|e| e.credential_revision.clone()),
        };
        manifest.validate()?;
        Ok(manifest)
    }

    /// Every rule a manifest must meet, on save and on load.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != MANIFEST_VERSION {
            return Err(format!(
                "unsupported sidecar manifest version {}",
                self.version
            ));
        }
        validate_slot_id(&self.slot_id)?;
        if self.secret_ref != secret_ref(&self.slot_id) {
            return Err("secretRef must be sidecar:<slotId>:bearer".into());
        }
        let name_len = self.display_name.chars().count();
        if name_len == 0
            || name_len > MAX_DISPLAY_NAME_CHARS
            || !is_clean_id(&self.display_name, MAX_DISPLAY_NAME_CHARS * 4)
        {
            return Err(format!(
                "displayName must be 1..={MAX_DISPLAY_NAME_CHARS} characters without control characters"
            ));
        }
        ValidatedLoopbackEndpoint::parse(&self.base_url).map_err(|e| e.to_string())?;
        for (field, path) in [
            ("eventsPath", &self.events_path),
            ("healthPath", &self.health_path),
            ("outboundPath", &self.outbound_path),
            ("shutdownPath", &self.shutdown_path),
        ] {
            if let Some(p) = path {
                validate_request_path(field, p).map_err(|e| e.to_string())?;
            }
        }
        if let Some(revision) = &self.credential_revision
            && !is_credential_revision(revision)
        {
            return Err("credentialRevision must be 32 lowercase hex characters".into());
        }
        if self.allowed_sender_ids.len() > MAX_ALLOWED_SENDERS {
            return Err(format!(
                "allowedSenderIds may list at most {MAX_ALLOWED_SENDERS} senders"
            ));
        }
        if self.allowed_sender_ids.iter().any(|s| !is_sender_id(s)) {
            return Err(SENDER_ID_RULE.into());
        }
        Ok(())
    }

    /// Non-secret settings for Settings; `has_bearer_token` comes from the secret store.
    pub fn settings(&self, has_bearer_token: bool) -> SidecarSlotSettings {
        SidecarSlotSettings {
            slot_id: self.slot_id.clone(),
            display_name: self.display_name.clone(),
            base_url: self.base_url.clone(),
            enabled: self.enabled,
            target_bot_id: self.target_bot_id.clone(),
            effective_runtime_mode: self.effective_runtime_mode.clone(),
            allowed_sender_ids: self.allowed_sender_ids.clone(),
            open_dm: self.open_dm,
            allow_attachments: self.allow_attachments,
            backpressure_policy: self.backpressure_policy,
            has_bearer_token,
            events_path: self.events_path.clone(),
            health_path: self.health_path.clone(),
            outbound_path: self.outbound_path.clone(),
            shutdown_path: self.shutdown_path.clone(),
        }
    }
}

const SENDER_ID_RULE: &str =
    "allowedSenderIds entries must be ids without commas, spaces or control characters";

/// An allowlisted sender id: no commas or whitespace, so a comma-separated list round-trips
/// losslessly through Settings and never splits one id into two.
fn is_sender_id(id: &str) -> bool {
    is_clean_id(id, super::gate::MAX_SENDER_ID_LEN)
        && !id.chars().any(|c| c == ',' || c.is_whitespace())
}

/// `^[a-z0-9][a-z0-9_-]{0,63}$`: safe as a file name and a secret name on every OS.
/// A fresh credential revision: 32 lowercase hex characters.
pub fn new_credential_revision() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn is_credential_revision(revision: &str) -> bool {
    revision.len() == 32
        && revision
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn validate_slot_id(slot_id: &str) -> Result<(), String> {
    let bytes = slot_id.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'));
    if !ok {
        return Err("slotId must match ^[a-z0-9][a-z0-9_-]{0,63}$".into());
    }
    // Device names Windows reserves for every file name, with or without an extension.
    let reserved = matches!(slot_id, "con" | "prn" | "aux" | "nul")
        || (slot_id.len() == 4
            && (slot_id.starts_with("com") || slot_id.starts_with("lpt"))
            && matches!(bytes[3], b'1'..=b'9'));
    if reserved {
        return Err(format!("slotId {slot_id} is a reserved device name"));
    }
    Ok(())
}

/// The secret store reference of a slot's bearer token.
pub fn secret_ref(slot_id: &str) -> String {
    format!("sidecar:{slot_id}:bearer")
}

fn normalize_sender_ids(ids: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() {
            continue;
        }
        if !is_sender_id(id) {
            return Err(SENDER_ID_RULE.into());
        }
        if !out.iter().any(|o| o == id) {
            out.push(id.to_owned());
        }
    }
    Ok(out)
}

/// Directory of slot manifests (`<dataDir>/sidecars`).
pub struct SidecarManifestStore {
    dir: PathBuf,
}

/// Creates `dir` (and its parents) and makes it owner-only on Unix.
pub(super) fn create_owner_only_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

impl SidecarManifestStore {
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, String> {
        let dir = dir.into();
        create_owner_only_dir(&dir).map_err(|e| format!("sidecar manifest dir: {e}"))?;
        Ok(Self { dir })
    }

    fn path(&self, slot_id: &str) -> Result<PathBuf, String> {
        validate_slot_id(slot_id)?;
        Ok(self.dir.join(format!("{slot_id}.json")))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Writes the manifest owner-only through a temporary file and a rename.
    pub fn save(&self, manifest: &SidecarSlotManifest) -> Result<(), String> {
        manifest.validate()?;
        let bytes = serde_json::to_vec_pretty(manifest).map_err(|e| e.to_string())?;
        goat2_host_kit::durable_fs::write_file_atomic_with_mode(
            &self.path(&manifest.slot_id)?,
            &bytes,
            0o600,
        )
        .map_err(|e| format!("save sidecar manifest: {e}"))
    }

    pub fn load(&self, slot_id: &str) -> Result<Option<SidecarSlotManifest>, String> {
        let path = self.path(slot_id)?;
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("read sidecar manifest: {e}")),
        };
        let manifest: SidecarSlotManifest = serde_json::from_slice(&bytes)
            .map_err(|e| format!("sidecar manifest {slot_id}: {e}"))?;
        if manifest.slot_id != slot_id {
            return Err(format!(
                "sidecar manifest {slot_id}: slotId does not match its file"
            ));
        }
        manifest.validate()?;
        Ok(Some(manifest))
    }

    /// Every valid manifest, sorted by slot id. A manifest that fails to load is skipped (and
    /// logged without its contents), so one bad file never blocks the other slots.
    pub fn list(&self) -> Vec<SidecarSlotManifest> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut ids: Vec<String> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let id = name.strip_suffix(".json")?;
                validate_slot_id(id).ok().map(|()| id.to_owned())
            })
            .collect();
        ids.sort();
        ids.into_iter()
            .filter_map(|id| match self.load(&id) {
                Ok(m) => m,
                Err(err) => {
                    tracing::warn!(slot_id = %id, %err, "skipping unreadable sidecar manifest");
                    None
                }
            })
            .collect()
    }

    pub fn remove(&self, slot_id: &str) -> Result<bool, String> {
        match std::fs::remove_file(self.path(slot_id)?) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(format!("remove sidecar manifest: {e}")),
        }
    }
}
