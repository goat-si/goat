use super::super::*;
use super::DreamModelPolicy;

const DREAM_MODEL_POLICY_REL_PATH: &str = ".dream/model_policy.json";
const MODEL_POLICY_SCHEMA_VERSION: u32 = 2;

/// Egress policy in `<memory_root>/.dream/model_policy.json`. Connected, authenticated, ready
/// and sandboxed providers are eligible by default. Revoke individual providers or use `"*"` to
/// permit only explicit `authorized_providers` grants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DreamModelConsentConfig {
    pub version: u32,
    #[serde(default)]
    pub policy: DreamModelPolicy,
    #[serde(default)]
    pub authorized_providers: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub revoked_providers: BTreeSet<String>,
}

impl Default for DreamModelConsentConfig {
    fn default() -> Self {
        Self {
            version: MODEL_POLICY_SCHEMA_VERSION,
            policy: DreamModelPolicy::Auto,
            authorized_providers: BTreeSet::new(),
            revoked_providers: BTreeSet::new(),
        }
    }
}

impl DreamModelConsentConfig {
    pub(in crate::memory::dream) fn from_providers<I, S>(providers: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let tokens: Vec<String> = providers
            .into_iter()
            .map(Into::into)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let has_opt_out_syntax = tokens.iter().any(|t| t.starts_with('!'));
        let mut authorized = BTreeSet::new();
        let mut revoked = BTreeSet::new();
        if tokens.is_empty() {
            // Default-ON opt-out mode: no providers revoked.
        } else if !has_opt_out_syntax {
            // Preserve legacy positive-only allowlist semantics.
            revoked.insert("*".to_owned());
            for tok in tokens {
                authorized.insert(tok);
            }
        } else {
            for tok in tokens {
                if let Some(neg) = tok.strip_prefix('!') {
                    let target = neg.trim();
                    if !target.is_empty() {
                        revoked.insert(target.to_owned());
                    }
                } else {
                    authorized.insert(tok);
                }
            }
            // Explicit per-provider opt-out always wins over a conflicting positive entry.
            for id in &revoked {
                if id != "*" {
                    authorized.remove(id);
                }
            }
        }
        Self {
            authorized_providers: authorized,
            revoked_providers: revoked,
            ..Self::default()
        }
    }

    /// Both the live settings and the durable policy must authorize an instance.
    pub(in crate::memory::dream) fn restrict_to(&mut self, live: &Self) {
        if live.revoked_providers.contains("*") {
            self.authorized_providers = live
                .authorized_providers
                .iter()
                .filter(|id| self.is_provider_authorized(id))
                .cloned()
                .collect();
        }
        self.revoked_providers
            .extend(live.revoked_providers.iter().cloned());
    }

    pub fn is_provider_authorized(&self, provider_instance_id: &str) -> bool {
        let trimmed = provider_instance_id.trim();
        if trimmed.is_empty() {
            return false;
        }
        if self.revoked_providers.contains(trimmed) {
            return false;
        }
        if self.revoked_providers.contains("*") {
            return self.authorized_providers.contains(trimmed);
        }
        true
    }
}

/// Symlink-safe atomic store for `<memory_root>/.dream/model_policy.json`.
#[derive(Debug, Clone)]
pub struct DreamModelConsentStore {
    memory_root: PathBuf,
}

impl DreamModelConsentStore {
    pub fn new(memory_root: PathBuf) -> Self {
        Self { memory_root }
    }

    pub fn path(&self) -> PathBuf {
        self.memory_root.join(DREAM_MODEL_POLICY_REL_PATH)
    }

    pub fn load(&self) -> Result<DreamModelConsentConfig, MemoryError> {
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_MODEL_POLICY_REL_PATH))?;
        let raw = match fs::read_to_string(&abs) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(DreamModelConsentConfig::default());
            }
            Err(e) => return Err(MemoryError::Io(e)),
        };
        // Only an absent file is a fresh install. Blank or torn writes must fail closed.
        let mut parsed: DreamModelConsentConfig = serde_json::from_str(&raw)?;
        if parsed.version > MODEL_POLICY_SCHEMA_VERSION {
            return Err(MemoryError::InvalidRequest(format!(
                "unsupported dream model policy schema version {}",
                parsed.version
            )));
        }
        // Preserve a nonempty v1 allowlist with `"*"` to avoid broadening consent. An empty
        // list (e.g. only a model was set) adopts the v2 connected-provider default.
        if parsed.version <= 1 {
            parsed.version = MODEL_POLICY_SCHEMA_VERSION;
            if !parsed.authorized_providers.is_empty() {
                parsed.revoked_providers.insert("*".to_owned());
            }
        }
        Ok(parsed)
    }

    pub fn save(&self, cfg: &DreamModelConsentConfig) -> Result<(), MemoryError> {
        ensure_dir_no_symlinks(&self.memory_root, Path::new(WATERMARK_DIR))?;
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_MODEL_POLICY_REL_PATH))?;
        let bytes = serde_json::to_vec_pretty(cfg)?;
        atomic_write_bytes_no_symlinks(&abs, &bytes)
    }

    /// Explicitly grants persistent memory-egress consent to `provider_instance_id`.
    pub fn grant_provider_egress(
        &self,
        provider_instance_id: impl Into<String>,
    ) -> Result<DreamModelConsentConfig, MemoryError> {
        let mut cfg = self.load()?;
        let id = provider_instance_id.into();
        cfg.version = MODEL_POLICY_SCHEMA_VERSION;
        cfg.revoked_providers.remove(&id);
        cfg.authorized_providers.insert(id);
        self.save(&cfg)?;
        Ok(cfg)
    }

    /// Revokes persistent memory-egress consent from `provider_instance_id`.
    pub fn revoke_provider_egress(
        &self,
        provider_instance_id: &str,
    ) -> Result<DreamModelConsentConfig, MemoryError> {
        let mut cfg = self.load()?;
        cfg.version = MODEL_POLICY_SCHEMA_VERSION;
        cfg.authorized_providers.remove(provider_instance_id);
        cfg.revoked_providers
            .insert(provider_instance_id.to_owned());
        self.save(&cfg)?;
        Ok(cfg)
    }

    /// Atomically replace `.dream/model_policy.json` consent rules from
    /// `HostSettings::memory_dream_authorized_providers`. Empty enables connected providers.
    /// Positive-only lists and `!*` require explicit grants. `!<id>` overrides a grant.
    pub fn set_authorized_providers<I, S>(
        &self,
        providers: I,
    ) -> Result<DreamModelConsentConfig, MemoryError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut cfg = self.load()?;
        cfg.version = MODEL_POLICY_SCHEMA_VERSION;
        let rules = DreamModelConsentConfig::from_providers(providers);
        cfg.authorized_providers = rules.authorized_providers;
        cfg.revoked_providers = rules.revoked_providers;
        self.save(&cfg)?;
        Ok(cfg)
    }

    /// Persists the preferred [`DreamModelPolicy`] (`Auto`, `DeterministicOnly`, or `Pinned`).
    pub fn set_policy(
        &self,
        policy: DreamModelPolicy,
    ) -> Result<DreamModelConsentConfig, MemoryError> {
        let mut cfg = self.load()?;
        cfg.policy = policy;
        self.save(&cfg)?;
        Ok(cfg)
    }
}
