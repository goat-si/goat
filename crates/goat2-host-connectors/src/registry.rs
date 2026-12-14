//! Persisted connector registry (`<dataDir>/connectors/<id>.json`), verifier-only `Connected`
//! onboarding transitions, and `surface_hash` widening -> `NeedsReconsent`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::{
    CONNECTOR_INSTRUCTIONS_MAX_CHARS, ConnectorAccountRef, ConnectorHealthStatus,
    ConnectorManifestRecord, ConnectorOnboardingState, is_valid_connector_id,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Declared tool surface summary used to compute a deterministic `surface_hash`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSurfaceDescriptor {
    pub name: String,
    pub read_only_hint: Option<bool>,
    pub destructive_hint: Option<bool>,
    pub schema_digest: String,
}

/// Computes a deterministic SHA-256 hex digest over sorted tool descriptors and allowed hosts.
pub fn compute_surface_hash(
    tools: &[ToolSurfaceDescriptor],
    allowed_hosts: &[String],
) -> String {
    let mut sorted_tools = tools.to_vec();
    sorted_tools.sort_by(|a, b| a.name.cmp(&b.name));
    let mut sorted_hosts = allowed_hosts.to_vec();
    sorted_hosts.sort();
    sorted_hosts.dedup();
    let payload = serde_json::json!({
        "tools": sorted_tools,
        "allowedHosts": sorted_hosts,
    });
    let bytes = serde_json::to_vec(&payload).unwrap_or_default();
    let digest = Sha256::digest(&bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Errors produced by `ConnectorRegistry`.
#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("invalid connector id: {0}")]
    InvalidId(String),
    #[error("connector not found: {0}")]
    NotFound(String),
    #[error("custom instructions exceed {CONNECTOR_INSTRUCTIONS_MAX_CHARS} characters")]
    InstructionsTooLong,
    #[error("connector onboarding state cannot transition to connected without host verifier")]
    VerifierRequired,
    #[error("io error: {0}")]
    Io(String),
}

/// Thread-safe, disk-persisted registry of personal connectors (zero raw secrets).
pub struct ConnectorRegistry {
    dir: PathBuf,
    records: Mutex<BTreeMap<String, ConnectorManifestRecord>>,
}

impl ConnectorRegistry {
    /// Opens (or initializes) `<data_dir>/connectors/`.
    pub fn open(data_dir: &Path) -> Result<Self, RegistryError> {
        let dir = data_dir.join("connectors");
        fs::create_dir_all(&dir).map_err(|e| RegistryError::Io(e.to_string()))?;
        let mut records = BTreeMap::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) != Some("json") {
                    continue;
                }
                if let Ok(raw) = fs::read(&path)
                    && let Ok(rec) = serde_json::from_slice::<ConnectorManifestRecord>(&raw)
                    && is_valid_connector_id(&rec.id)
                {
                    records.insert(rec.id.clone(), rec);
                }
            }
        }
        Ok(Self {
            dir,
            records: Mutex::new(records),
        })
    }

    /// Returns all persisted connector records sorted by ID.
    pub fn list(&self) -> Vec<ConnectorManifestRecord> {
        let guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        guard.values().cloned().collect()
    }

    /// Reads one connector record by ID.
    pub fn get(&self, id: &str) -> Option<ConnectorManifestRecord> {
        let guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(id).cloned()
    }

    /// Inserts or replaces a connector record (never allows non-verifier writes to claim `Connected`
    /// unless already `Connected` with matching surface hash).
    pub fn upsert(&self, mut record: ConnectorManifestRecord) -> Result<ConnectorManifestRecord, RegistryError> {
        if !is_valid_connector_id(&record.id) {
            return Err(RegistryError::InvalidId(record.id));
        }
        if let Some(instr) = &record.custom_instructions
            && instr.chars().count() > CONNECTOR_INSTRUCTIONS_MAX_CHARS
        {
            return Err(RegistryError::InstructionsTooLong);
        }
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let already_verified = guard.get(&record.id).is_some_and(|prev| {
            prev.onboarding_state == ConnectorOnboardingState::Connected
                && prev.consented_surface_hash.as_deref() == Some(record.surface_hash.as_str())
        });
        if record.onboarding_state == ConnectorOnboardingState::Connected && !already_verified {
            return Err(RegistryError::VerifierRequired);
        }
        if record.consented_surface_hash.is_some()
            && record.consented_surface_hash.as_deref() != Some(record.surface_hash.as_str())
        {
            record.onboarding_state = ConnectorOnboardingState::NeedsReconsent;
            record.health = ConnectorHealthStatus::NeedsReconsent;
        }
        self.write_record(&record)?;
        guard.insert(record.id.clone(), record.clone());
        Ok(record)
    }

    /// Host-only verifier transition: marks a connector `Connected` after live token / `tools/list`
    /// verification, updating `surface_hash` and detecting widening.
    pub fn mark_host_verified(
        &self,
        id: &str,
        observed_surface_hash: String,
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let Some(rec) = guard.get_mut(id) else {
            return Err(RegistryError::NotFound(id.to_owned()));
        };
        rec.surface_hash = observed_surface_hash.clone();
        match &rec.consented_surface_hash {
            Some(consented) if consented != &observed_surface_hash => {
                // Any widening (new read OR write tool, changed schema, new host) forces re-consent.
                rec.onboarding_state = ConnectorOnboardingState::NeedsReconsent;
                rec.health = ConnectorHealthStatus::NeedsReconsent;
                rec.health_detail = Some(
                    "Connector tool surface changed since last consent; re-consent required."
                        .to_owned(),
                );
            }
            _ => {
                rec.consented_surface_hash = Some(observed_surface_hash);
                rec.onboarding_state = ConnectorOnboardingState::Connected;
                rec.health = ConnectorHealthStatus::Healthy;
                rec.health_detail = None;
            }
        }
        let cloned = rec.clone();
        self.write_record(&cloned)?;
        Ok(cloned)
    }

    /// Records explicit human re-consent for the current `surface_hash`.
    pub fn record_human_reconsent(&self, id: &str) -> Result<ConnectorManifestRecord, RegistryError> {
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let Some(rec) = guard.get_mut(id) else {
            return Err(RegistryError::NotFound(id.to_owned()));
        };
        rec.consented_surface_hash = Some(rec.surface_hash.clone());
        rec.onboarding_state = ConnectorOnboardingState::Connected;
        rec.health = ConnectorHealthStatus::Healthy;
        rec.health_detail = None;
        let cloned = rec.clone();
        self.write_record(&cloned)?;
        Ok(cloned)
    }

    /// Updates custom instructions (<= 4096 chars).
    pub fn set_custom_instructions(
        &self,
        id: &str,
        instructions: Option<String>,
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let cleaned = instructions
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if let Some(ref text) = cleaned
            && text.chars().count() > CONNECTOR_INSTRUCTIONS_MAX_CHARS
        {
            return Err(RegistryError::InstructionsTooLong);
        }
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let Some(rec) = guard.get_mut(id) else {
            return Err(RegistryError::NotFound(id.to_owned()));
        };
        rec.custom_instructions = cleaned;
        let cloned = rec.clone();
        self.write_record(&cloned)?;
        Ok(cloned)
    }

    /// Mutates account metadata slots (`rename`, `remove`, `set_default`, `upsert`).
    pub fn update_accounts(
        &self,
        id: &str,
        mutator: impl FnOnce(&mut Vec<ConnectorAccountRef>),
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let Some(rec) = guard.get_mut(id) else {
            return Err(RegistryError::NotFound(id.to_owned()));
        };
        mutator(&mut rec.accounts);
        let cloned = rec.clone();
        self.write_record(&cloned)?;
        Ok(cloned)
    }

    /// Removes a connector record from memory and disk.
    pub fn remove(&self, id: &str) -> Result<bool, RegistryError> {
        if !is_valid_connector_id(id) {
            return Err(RegistryError::InvalidId(id.to_owned()));
        }
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let existed = guard.remove(id).is_some();
        let path = self.record_path(id);
        if path.exists() {
            fs::remove_file(&path).map_err(|e| RegistryError::Io(e.to_string()))?;
        }
        Ok(existed)
    }

    fn record_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn write_record(&self, record: &ConnectorManifestRecord) -> Result<(), RegistryError> {
        let path = self.record_path(&record.id);
        let tmp = self
            .dir
            .join(format!(".{}.{}.tmp", record.id, uuid::Uuid::new_v4()));
        let bytes = serde_json::to_vec_pretty(record)
            .map_err(|e| RegistryError::Io(e.to_string()))?;
        fs::write(&tmp, &bytes).map_err(|e| RegistryError::Io(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, &path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            RegistryError::Io(e.to_string())
        })
    }
}
