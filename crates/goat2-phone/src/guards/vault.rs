//! Scoped in-memory secret providers.

use super::*;

// ---------------------------------------------------------------------------
// Scoped in-memory secret vault & provider
// ---------------------------------------------------------------------------

/// Strict scope policy enforced before any secret bytes are resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretScopePolicy {
    pub allowed_bundles: Vec<String>,
    pub allowed_fields: Vec<String>,
    pub require_foreground: bool,
}

impl SecretScopePolicy {
    pub fn for_bundles(bundles: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            allowed_bundles: bundles.into_iter().map(Into::into).collect(),
            allowed_fields: Vec::new(),
            require_foreground: true,
        }
    }

    pub fn with_allowed_fields(
        mut self,
        fields: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.allowed_fields = fields.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_require_foreground(mut self, require_foreground: bool) -> Self {
        self.require_foreground = require_foreground;
        self
    }

    pub fn validate(
        &self,
        handle: &SecretHandle,
        scope: &SecretAccessScope,
    ) -> Result<(), PhoneError> {
        let fg = scope
            .foreground_bundle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if self.require_foreground && fg.is_none() {
            return Err(PhoneError::SecretScopeMismatch {
                handle: handle.as_str().to_owned(),
                bundle: "<missing_foreground>".to_owned(),
            });
        }
        if self.allowed_bundles.is_empty() {
            return Err(PhoneError::SecretScopeMismatch {
                handle: handle.as_str().to_owned(),
                bundle: fg.unwrap_or("<unknown>").to_owned(),
            });
        }
        let bundle_allowed = match fg {
            Some(bundle) => self
                .allowed_bundles
                .iter()
                .any(|allowed| allowed == bundle || allowed == "*"),
            None => self.allowed_bundles.iter().any(|allowed| allowed == "*"),
        };
        if !bundle_allowed {
            return Err(PhoneError::SecretScopeMismatch {
                handle: handle.as_str().to_owned(),
                bundle: fg.unwrap_or("<unknown>").to_owned(),
            });
        }
        if !self.allowed_fields.is_empty() {
            let field = scope
                .target_field
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let field_allowed = field.is_some_and(|f| {
                self.allowed_fields
                    .iter()
                    .any(|allowed| allowed == f || allowed == "*")
            });
            if !field_allowed {
                return Err(PhoneError::SecretScopeMismatch {
                    handle: handle.as_str().to_owned(),
                    bundle: format!(
                        "{} (field:{})",
                        fg.unwrap_or("<unknown>"),
                        field.unwrap_or("<unspecified>")
                    ),
                });
            }
        }
        Ok(())
    }
}

/// Deterministic in-memory zeroizing vault for tests, mock demos, and host embedding.
#[derive(Default)]
pub struct InMemoryVault {
    entries: BTreeMap<String, (SecretHandle, SecretScopePolicy, String, SecretValue)>,
}

impl fmt::Debug for InMemoryVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let aliases: Vec<&str> = self.entries.keys().map(String::as_str).collect();
        f.debug_struct("InMemoryVault")
            .field("aliases", &aliases)
            .finish()
    }
}

impl InMemoryVault {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_default_mock_passcode() -> Self {
        let mut vault = Self::new();
        let handle = SecretHandle::new("iphone.passcode").expect("static handle is valid");
        vault.insert(
            handle,
            SecretScopePolicy::for_bundles(["com.apple.springboard"]),
            "Mock device lockscreen passcode",
            "000000",
        );
        vault
    }

    pub fn insert(
        &mut self,
        handle: SecretHandle,
        scope: SecretScopePolicy,
        description: impl Into<String>,
        raw_secret: impl Into<String>,
    ) {
        let key = handle.as_str().to_owned();
        self.entries.insert(
            key,
            (
                handle,
                scope,
                description.into(),
                SecretValue::new(raw_secret.into()),
            ),
        );
    }
}

#[async_trait]
impl SecretProvider for InMemoryVault {
    fn provider_id(&self) -> &'static str {
        "in_memory_vault"
    }

    async fn list_aliases(&self) -> Result<Vec<SecretAliasMeta>, PhoneError> {
        Ok(self
            .entries
            .values()
            .map(|(handle, scope, desc, _)| SecretAliasMeta {
                handle: handle.clone(),
                allowed_bundles: scope.allowed_bundles.clone(),
                description: desc.clone(),
            })
            .collect())
    }

    async fn resolve(
        &self,
        handle: &SecretHandle,
        scope: &SecretAccessScope,
    ) -> Result<SecretValue, PhoneError> {
        let (_, policy, _, val) = self
            .entries
            .get(handle.as_str())
            .ok_or_else(|| PhoneError::SecretNotFound(handle.as_str().to_owned()))?;
        policy.validate(handle, scope)?;
        Ok(SecretValue::new(val.expose_for_driver().to_owned()))
    }
}

/// In-memory zeroizing [`SecretProvider`] backed by [`InMemoryVault`].
#[derive(Default, Debug)]
pub struct InMemorySecretProvider {
    vault: InMemoryVault,
}

impl InMemorySecretProvider {
    pub fn new() -> Self {
        Self {
            vault: InMemoryVault::new(),
        }
    }

    pub fn with_default_mock_passcode() -> Self {
        Self {
            vault: InMemoryVault::with_default_mock_passcode(),
        }
    }

    pub fn insert(
        &mut self,
        handle: SecretHandle,
        allowed_bundles: Vec<String>,
        description: impl Into<String>,
        raw_secret: impl Into<String>,
    ) {
        self.vault.insert(
            handle,
            SecretScopePolicy::for_bundles(allowed_bundles),
            description,
            raw_secret,
        );
    }

    pub fn insert_scoped(
        &mut self,
        handle: SecretHandle,
        scope: SecretScopePolicy,
        description: impl Into<String>,
        raw_secret: impl Into<String>,
    ) {
        self.vault.insert(handle, scope, description, raw_secret);
    }
}

#[async_trait]
impl SecretProvider for InMemorySecretProvider {
    fn provider_id(&self) -> &'static str {
        self.vault.provider_id()
    }

    async fn list_aliases(&self) -> Result<Vec<SecretAliasMeta>, PhoneError> {
        self.vault.list_aliases().await
    }

    async fn resolve(
        &self,
        handle: &SecretHandle,
        scope: &SecretAccessScope,
    ) -> Result<SecretValue, PhoneError> {
        self.vault.resolve(handle, scope).await
    }
}
