//! Atomic agent-initiated Vault save (`secret.set`, `secret.create`, `secret.rotate`),
//! update (`secret.update`), password rollback (`secret.restore_previous_password`),
//! agent-safe login field lookup (`secret.prepare_fill`), and delete (`secret.delete`) operations.
//!
//! Every operation holds one vault lock (`dir_lock` + `core.hold()`) across index lookup, sealed
//! policy/kind/site verification, run-fence re-check, and commit, so display-index metadata loss
//! cannot weaken `NeverShare`, bound sites on saved logins stay strictly immutable to agents, and
//! concurrent replacements cannot slip between check and write.

use goat2_contracts::{
    ManagedSecretEntry, SecretPlaintext, SecretScope, SecretSourceKind, ThreadId,
    VaultAgentAccessPolicy, VaultAuditAction, VaultItemKind,
};
use zeroize::Zeroizing;

use super::envelope::Format;
use super::items::{
    Identity, LoginCustomField, LoginPayload, VaultItem, VaultPayload, is_listed_by_name,
    is_never_shared, is_read_by_name, listed_kind,
};
use super::password_gen::{PasswordGenError, PasswordGenerationSpec, generate_password};
use super::{
    Content, MAX_MANAGED_SECRETS, ManagedSecretsVault, NewEntry, SealedEntry, VaultError, blocking,
    goes_without_card, managed_record, new_secret_id, records, saved_for_origin, saved_site,
    validate_domain, validate_id, validate_name, validate_plaintext,
};
use crate::requests::normalize_secret_origin;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSaveMode {
    Set,
    Create,
    Rotate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSaveOutcome {
    Created,
    Rotated,
    Updated,
    Restored,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentVaultError<E> {
    Vault(VaultError),
    NeverShared,
    OtherSite,
    /// Agents and bots may never add, remove, or modify bound `origins`/`urls`/`domain` on a
    /// saved Vault login or item; site-binding mutations require the owner UI.
    SiteBindingImmutable,
    /// Rollback or `previous-password` fill was requested on a login with no prior password.
    NoPreviousPassword,
    /// Requested custom secondary secret field was not found on the target login.
    FieldNotFound,
    /// Multiple items match the selector (e.g. two logins with the same name); pass an explicit id.
    AmbiguousItem,
    /// Item requires owner approval (`AskEveryTime` / `AlwaysAskOnce`) before agent fill.
    NeedsApproval,
    /// Declarative password generation rule was invalid or unsatisfiable.
    PasswordGen(PasswordGenError),
    PartlyDeleted,
    Aborted(E),
}

impl<E> From<VaultError> for AgentVaultError<E> {
    fn from(error: VaultError) -> Self {
        Self::Vault(error)
    }
}

impl<E> From<PasswordGenError> for AgentVaultError<E> {
    fn from(error: PasswordGenError) -> Self {
        Self::PasswordGen(error)
    }
}

/// Captures any attempt on an agent `update` call to add, remove, or modify a saved item's bound
/// site/origins/URLs so the vault boundary rejects it atomically.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentSiteBindingAttempt {
    pub site_present: bool,
    pub origin_present: bool,
    pub origins_present: bool,
    pub url_present: bool,
    pub urls_present: bool,
    pub domain_present: bool,
}

impl AgentSiteBindingAttempt {
    pub fn any_present(&self) -> bool {
        self.site_present
            || self.origin_present
            || self.origins_present
            || self.url_present
            || self.urls_present
            || self.domain_present
    }
}

/// Custom labeled secondary secret field input for agent create/update.
#[derive(Clone)]
pub struct AgentCustomFieldInput {
    pub label: String,
    pub value: Option<SecretPlaintext>,
    pub generate: Option<PasswordGenerationSpec>,
}

impl std::fmt::Debug for AgentCustomFieldInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentCustomFieldInput")
            .field("label", &self.label)
            .field("has_value", &self.value.is_some())
            .field("generate", &self.generate)
            .finish()
    }
}

/// Input for creating a Vault login through an agent call (supporting zero-knowledge password
/// generation and custom labeled secondary secret fields).
#[derive(Clone)]
pub struct AgentCreateLoginInput {
    pub name: String,
    pub site: String,
    pub username: SecretPlaintext,
    pub password: Option<SecretPlaintext>,
    pub generate: Option<PasswordGenerationSpec>,
    pub custom_fields: Vec<AgentCustomFieldInput>,
}

impl std::fmt::Debug for AgentCreateLoginInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentCreateLoginInput")
            .field("name", &self.name)
            .field("site", &self.site)
            .field("has_password", &self.password.is_some())
            .field("generate", &self.generate)
            .field("custom_fields_count", &self.custom_fields.len())
            .finish()
    }
}

/// Input for agent-initiated Vault update (`secret.update`).
#[derive(Clone, Default)]
pub struct AgentUpdateInput {
    pub id: Option<String>,
    pub name: Option<String>,
    pub value: Option<SecretPlaintext>,
    pub generate: Option<PasswordGenerationSpec>,
    pub restore_previous_password: bool,
    pub custom_fields: Vec<AgentCustomFieldInput>,
    pub remove_custom_fields: Vec<String>,
    pub site_binding_attempt: AgentSiteBindingAttempt,
}

impl std::fmt::Debug for AgentUpdateInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentUpdateInput")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("has_value", &self.value.is_some())
            .field("generate", &self.generate)
            .field("restore_previous_password", &self.restore_previous_password)
            .field("custom_fields_count", &self.custom_fields.len())
            .field("remove_custom_fields", &self.remove_custom_fields)
            .field("site_binding_attempt", &self.site_binding_attempt)
            .finish()
    }
}

/// Which secret field of a saved login an agent wants to fill safely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentLoginField {
    Password,
    PreviousPassword,
    Custom(String),
}

impl AgentLoginField {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        match trimmed.to_ascii_lowercase().as_str() {
            "password" | "current-password" | "current_password" => Some(Self::Password),
            "previous-password" | "previous_password" => Some(Self::PreviousPassword),
            _ => {
                let label = trimmed
                    .strip_prefix("custom:")
                    .or_else(|| trimmed.strip_prefix("CUSTOM:"))
                    .unwrap_or(trimmed)
                    .trim();
                (!label.is_empty()).then(|| Self::Custom(label.to_owned()))
            }
        }
    }

    pub fn canonical_label(&self) -> String {
        match self {
            Self::Password => "password".to_owned(),
            Self::PreviousPassword => "previous-password".to_owned(),
            Self::Custom(label) => format!("custom:{label}"),
        }
    }
}

/// Metadata-only outcome of an agent Vault create/update/rollback call. Never carries plaintext.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentVaultMutationSummary {
    pub outcome: AgentSaveOutcome,
    pub entry: ManagedSecretEntry,
    pub generated: bool,
    pub generated_length: Option<usize>,
    pub custom_field_labels: Vec<String>,
}

/// Resolved secret field extracted from a saved login for host-side `SecretRef` minting.
/// Never serialized or returned to agents; `Debug` is redacted.
pub struct ResolvedLoginField {
    pub entry_id: String,
    pub entry_name: String,
    pub canonical_origin: String,
    pub field: AgentLoginField,
    pub value: Zeroizing<String>,
}

impl std::fmt::Debug for ResolvedLoginField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedLoginField")
            .field("entry_id", &self.entry_id)
            .field("entry_name", &self.entry_name)
            .field("canonical_origin", &self.canonical_origin)
            .field("field", &self.field)
            .field("value", &"<redacted>")
            .finish()
    }
}

/// Deterministic match for the entry an agent addresses by name (same order as `list()` + `find()`).
fn find_listed_by_name_pos(entries: &[ManagedSecretEntry], name: &str) -> Option<usize> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name.eq_ignore_ascii_case(name) && is_listed_by_name(e))
        .min_by(|(_, a), (_, b)| a.id.cmp(&b.id))
        .map(|(idx, _)| idx)
}

fn find_updatable_pos<E>(
    entries: &[ManagedSecretEntry],
    id: Option<&str>,
    name: Option<&str>,
) -> Result<usize, AgentVaultError<E>> {
    if let Some(id) = id {
        let id = validate_id(id)?;
        return entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(VaultError::NotFound.into());
    }
    let Some(name) = name else {
        return Err(VaultError::InvalidName.into());
    };
    let name = validate_name(name)?;
    let matches: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            e.name.eq_ignore_ascii_case(&name)
                && matches!(
                    listed_kind(e),
                    VaultItemKind::Login | VaultItemKind::Secret | VaultItemKind::ApiKey
                )
        })
        .map(|(idx, _)| idx)
        .collect();
    match matches.as_slice() {
        [] => Err(VaultError::NotFound.into()),
        [only] => Ok(*only),
        _ => Err(AgentVaultError::AmbiguousItem),
    }
}

fn find_login_pos<E>(
    entries: &[ManagedSecretEntry],
    id: Option<&str>,
    name: Option<&str>,
    origin: Option<&str>,
) -> Result<usize, AgentVaultError<E>> {
    if let Some(id) = id {
        let id = validate_id(id)?;
        return entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(VaultError::NotFound.into());
    }
    let name = name.map(validate_name).transpose()?;
    let matches: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            listed_kind(e) == VaultItemKind::Login
                && name
                    .as_deref()
                    .is_none_or(|n| e.name.eq_ignore_ascii_case(n))
                && origin.is_none_or(|o| saved_site(e.domain.as_deref()).as_deref() == Some(o))
        })
        .map(|(idx, _)| idx)
        .collect();
    match matches.as_slice() {
        [] => {
            if let (Some(n), Some(_)) = (name.as_deref(), origin)
                && entries.iter().any(|e| {
                    listed_kind(e) == VaultItemKind::Login && e.name.eq_ignore_ascii_case(n)
                })
            {
                return Err(AgentVaultError::OtherSite);
            }
            Err(VaultError::NotFound.into())
        }
        [only] => Ok(*only),
        _ => Err(AgentVaultError::AmbiguousItem),
    }
}

fn resolve_custom_field_input<E>(
    input: AgentCustomFieldInput,
) -> Result<LoginCustomField, AgentVaultError<E>> {
    let value = match (input.value, input.generate) {
        (Some(val), None) => val,
        (None, Some(spec)) => generate_password(&spec)?,
        _ => return Err(VaultError::Refused.into()),
    };
    Ok(LoginCustomField {
        label: input.label,
        value,
    })
}

impl ManagedSecretsVault {
    pub(super) fn hydrate_live_fingerprints(&self) {
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let index = match self.read_index() {
            Ok(index) => index,
            Err(err) => {
                tracing::warn!(
                    kind = err.kind(),
                    "failed to read vault index while hydrating live egress fingerprints"
                );
                return;
            }
        };
        let mut failed_entries = 0usize;
        for entry in &index.entries {
            let record = managed_record(entry);
            if self.core.is_item(&record).unwrap_or(false) {
                match self.read_item(entry) {
                    Ok(item) => {
                        let vals = item.fingerprint_values();
                        crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                            &self.dir, &entry.id, &vals,
                        );
                    }
                    Err(_) => failed_entries += 1,
                }
            } else {
                match self.core.open_record(&record) {
                    Ok(Some(raw)) => {
                        if let Ok(text) = std::str::from_utf8(raw.expose()) {
                            crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                                &self.dir,
                                &entry.id,
                                &[text.trim()],
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(_) => failed_entries += 1,
                }
            }
        }
        if failed_entries > 0 {
            tracing::warn!(
                failed_entries,
                "some vault entries could not be decrypted while hydrating live egress fingerprints"
            );
        } else {
            crate::outbound_egress_guard::mark_vault_dir_hydrated(&self.dir);
        }
    }

    pub(super) fn add_held_checked<E>(
        &self,
        held: &records::Held<'_>,
        new_entry: NewEntry,
        before_commit: impl FnOnce() -> Result<(), E>,
    ) -> Result<ManagedSecretEntry, AgentVaultError<E>> {
        let NewEntry {
            name,
            scope,
            domain,
            description,
            content,
        } = new_entry;
        let entry = ManagedSecretEntry {
            id: new_secret_id(),
            name,
            scope,
            domain,
            project_title: None,
            description,
            source: SecretSourceKind::LocalVault,
            provider_hint: None,
            created_at: goat2_engine_api::rfc3339_ms((self.clock)()),
            rotated_at: None,
            last_used_at: None,
            allow_cross_machine_auto_transfer: false,
            vault: match &content {
                Content::Value(_) => None,
                Content::Item(item) => Some(item.summary()),
            },
        };
        let new = match &content {
            Content::Value(_) => Identity::listed(&entry),
            Content::Item(item) => item.identity(),
        };
        let mut index = self.read_index()?;
        if index
            .entries
            .iter()
            .any(|e| new.clashes(&Identity::listed(e)))
        {
            return Err(VaultError::AlreadyExists.into());
        }
        if index.entries.len() >= MAX_MANAGED_SECRETS {
            return Err(VaultError::CapacityReached.into());
        }

        let mut unlocked = self.core.unlock_to_write(held)?;
        self.refuse_clash(&unlocked, &index.entries, &new)?;
        let plain;
        let (format, bytes) = match &content {
            Content::Value(value) => (Format::Value, value.as_str().as_bytes()),
            Content::Item(item) => {
                plain = item.to_plain()?;
                unlocked.allow_items()?;
                (Format::Item, plain.as_slice())
            }
        };
        before_commit().map_err(AgentVaultError::Aborted)?;
        let before = index.clone();
        index.entries.push(entry.clone());
        unlocked.replace_record(
            format,
            &managed_record(&entry),
            bytes,
            || self.write_index(&index),
            || self.put_index_back(&before),
        )?;
        match &content {
            Content::Value(value) => crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                &self.dir,
                &entry.id,
                &[value.as_str().trim()],
            ),
            Content::Item(item) => {
                let vals = item.fingerprint_values();
                crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                    &self.dir, &entry.id, &vals,
                );
            }
        }
        self.record_change(VaultAuditAction::Created, &entry.id);
        Ok(entry)
    }

    /// Atomically creates or rotates an agent-writable secret under a single vault lock,
    /// enforcing the authoritative sealed `NeverShare` policy, kind, name, and site.
    pub fn save_for_agent<E>(
        &self,
        name: &str,
        site: Option<&str>,
        value: SecretPlaintext,
        mode: AgentSaveMode,
        before_commit: impl Fn() -> Result<(), E>,
    ) -> Result<(AgentSaveOutcome, ManagedSecretEntry), AgentVaultError<E>> {
        let name = validate_name(name)?;
        let site = validate_domain(site)?;
        validate_plaintext(&value)?;
        let wanted_site = saved_site(site.as_deref());

        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            let held = self.core.hold()?;
            before_commit().map_err(AgentVaultError::Aborted)?;
            let mut index = self.read_index()?;
            let Some(pos) = find_listed_by_name_pos(&index.entries, &name) else {
                if mode == AgentSaveMode::Rotate {
                    return Err(VaultError::NotFound.into());
                }
                let created = self.add_held_checked(
                    &held,
                    NewEntry {
                        name,
                        scope: SecretScope::Global,
                        domain: site,
                        description: None,
                        content: Content::Value(value),
                    },
                    before_commit,
                )?;
                return Ok((AgentSaveOutcome::Created, created));
            };

            let before = index.clone();
            let entry = &mut index.entries[pos];
            let record = managed_record(entry);
            let unlocked = self.core.unlock_to_write(&held)?;
            let plain;
            let (format, bytes, fp_vals): (Format, &[u8], Vec<String>) =
                match self.open_entry_sealed(&unlocked, entry)? {
                    SealedEntry::Item(mut item) => {
                        if item.access == Some(VaultAgentAccessPolicy::NeverShare) {
                            return Err(AgentVaultError::NeverShared);
                        }
                        if !is_read_by_name(&item.kind())
                            || matches!(item.access, Some(VaultAgentAccessPolicy::Unknown(_)))
                        {
                            return Err(VaultError::Refused.into());
                        }
                        if !item.name.eq_ignore_ascii_case(&name) {
                            return Err(VaultError::Storage.into());
                        }
                        if mode == AgentSaveMode::Create {
                            return Err(VaultError::AlreadyExists.into());
                        }
                        let saved_for = saved_site(item.domain.as_deref());
                        if wanted_site.is_some() && wanted_site != saved_for {
                            return Err(AgentVaultError::OtherSite);
                        }
                        before_commit().map_err(AgentVaultError::Aborted)?;
                        item.replace_value(value)?;
                        entry.domain.clone_from(&item.domain);
                        entry.vault = Some(item.summary());
                        let vals = item
                            .fingerprint_values()
                            .into_iter()
                            .map(str::to_owned)
                            .collect();
                        plain = item.to_plain()?;
                        (Format::Item, plain.as_slice(), vals)
                    }
                    SealedEntry::RawValue => {
                        if is_never_shared(entry) {
                            return Err(AgentVaultError::NeverShared);
                        }
                        if mode == AgentSaveMode::Create {
                            return Err(VaultError::AlreadyExists.into());
                        }
                        let saved_for = saved_site(entry.domain.as_deref());
                        if wanted_site.is_some() && wanted_site != saved_for {
                            return Err(AgentVaultError::OtherSite);
                        }
                        before_commit().map_err(AgentVaultError::Aborted)?;
                        (
                            Format::Value,
                            value.as_str().as_bytes(),
                            vec![value.as_str().trim().to_owned()],
                        )
                    }
                };
            entry.rotated_at = Some(goat2_engine_api::rfc3339_ms((self.clock)()));
            let updated = entry.clone();
            unlocked.replace_record(
                format,
                &record,
                bytes,
                || self.write_index(&index),
                || self.put_index_back(&before),
            )?;
            let fp_refs: Vec<&str> = fp_vals.iter().map(String::as_str).collect();
            crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                &self.dir,
                &updated.id,
                &fp_refs,
            );
            self.record_change(VaultAuditAction::Changed, &updated.id);
            Ok((AgentSaveOutcome::Rotated, updated))
        })
    }

    /// Generates a new secret server-side from `spec` and saves/rotates it atomically without ever
    /// exposing plaintext to callers or transcripts.
    pub fn save_generated_for_agent<E>(
        &self,
        name: &str,
        site: Option<&str>,
        spec: &PasswordGenerationSpec,
        mode: AgentSaveMode,
        before_commit: impl Fn() -> Result<(), E>,
    ) -> Result<AgentVaultMutationSummary, AgentVaultError<E>> {
        let generated = generate_password(spec)?;
        let generated_length = generated.as_str().len();
        let (outcome, entry) = self.save_for_agent(name, site, generated, mode, before_commit)?;
        Ok(AgentVaultMutationSummary {
            outcome,
            entry,
            generated: true,
            generated_length: Some(generated_length),
            custom_field_labels: Vec::new(),
        })
    }

    /// Atomically creates a saved login through an agent call, supporting zero-knowledge
    /// declarative password generation and custom labeled secondary secret fields (e.g. PINs).
    pub fn create_login_for_agent<E>(
        &self,
        input: AgentCreateLoginInput,
        before_commit: impl Fn() -> Result<(), E>,
    ) -> Result<AgentVaultMutationSummary, AgentVaultError<E>> {
        let origin = normalize_secret_origin(&input.site).ok_or(VaultError::InvalidDomain)?;
        let (password, generated, generated_length) = match (input.password, input.generate) {
            (Some(pw), None) => (pw, false, None),
            (None, Some(spec)) => {
                let pw = generate_password(&spec)?;
                let len = pw.as_str().len();
                (pw, true, Some(len))
            }
            _ => return Err(VaultError::Refused.into()),
        };

        let mut custom_fields = Vec::with_capacity(input.custom_fields.len());
        for field in input.custom_fields {
            custom_fields.push(resolve_custom_field_input(field)?);
        }

        let item = VaultItem {
            name: input.name,
            domain: Some(origin),
            access: None,
            payload: VaultPayload::Login(LoginPayload {
                username: input.username,
                password,
                totp: None,
                previous_passwords: Vec::new(),
                custom_fields,
            }),
        }
        .checked()?;
        let custom_field_labels = match &item.payload {
            VaultPayload::Login(login) => login.custom_field_labels(),
            _ => Vec::new(),
        };
        let (name, domain) = (item.name.clone(), item.domain.clone());

        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            let held = self.core.hold()?;
            before_commit().map_err(AgentVaultError::Aborted)?;
            let created = self.add_held_checked(
                &held,
                NewEntry {
                    name,
                    scope: SecretScope::Global,
                    domain,
                    description: None,
                    content: Content::Item(item),
                },
                before_commit,
            )?;
            Ok(AgentVaultMutationSummary {
                outcome: AgentSaveOutcome::Created,
                entry: created,
                generated,
                generated_length,
                custom_field_labels,
            })
        })
    }

    /// Atomically updates an existing agent-writable Vault secret or login under one vault lock.
    ///
    /// Security invariants enforced atomically under the vault lock:
    /// - Bound-site immutability: any attempt to add, remove, or modify bound `origins`/`urls`/
    ///   `site`/`domain` is rejected with [AgentVaultError::SiteBindingImmutable].
    /// - `NeverShare` items are always refused.
    /// - Declarative `generate` creates the replacement password server-side with zero plaintext
    ///   exposure, pushing the previous login password into `LoginPayload.previous_passwords`.
    /// - `restore_previous_password` rolls back `LoginPayload.previous_passwords[0]` to active.
    pub fn update_for_agent<E>(
        &self,
        input: AgentUpdateInput,
        before_commit: impl Fn() -> Result<(), E>,
    ) -> Result<AgentVaultMutationSummary, AgentVaultError<E>> {
        if input.site_binding_attempt.any_present() {
            return Err(AgentVaultError::SiteBindingImmutable);
        }
        if input.value.is_some() && input.generate.is_some() {
            return Err(VaultError::Refused.into());
        }
        if input.restore_previous_password && (input.value.is_some() || input.generate.is_some()) {
            return Err(VaultError::Refused.into());
        }
        let has_mutation = input.value.is_some()
            || input.generate.is_some()
            || input.restore_previous_password
            || !input.custom_fields.is_empty()
            || !input.remove_custom_fields.is_empty();
        if !has_mutation {
            return Err(VaultError::Refused.into());
        }

        let (replacement_value, generated, generated_length) = match (input.value, input.generate) {
            (Some(val), None) => {
                validate_plaintext(&val)?;
                (Some(val), false, None)
            }
            (None, Some(spec)) => {
                let pw = generate_password(&spec)?;
                let len = pw.as_str().len();
                (Some(pw), true, Some(len))
            }
            (None, None) => (None, false, None),
            (Some(_), Some(_)) => return Err(VaultError::Refused.into()),
        };

        let mut resolved_custom = Vec::with_capacity(input.custom_fields.len());
        for field in input.custom_fields {
            resolved_custom.push(resolve_custom_field_input(field)?);
        }

        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            let held = self.core.hold()?;
            before_commit().map_err(AgentVaultError::Aborted)?;
            let mut index = self.read_index()?;
            let pos =
                find_updatable_pos(&index.entries, input.id.as_deref(), input.name.as_deref())?;
            let before = index.clone();
            let entry = &mut index.entries[pos];
            let record = managed_record(entry);
            let mut unlocked = self.core.unlock_to_write(&held)?;
            let mut custom_field_labels = Vec::new();
            let outcome;
            let plain;
            let (format, bytes) = match self.open_entry_sealed(&unlocked, entry)? {
                SealedEntry::Item(mut item) => {
                    if item.access == Some(VaultAgentAccessPolicy::NeverShare) {
                        return Err(AgentVaultError::NeverShared);
                    }
                    if matches!(item.access, Some(VaultAgentAccessPolicy::Unknown(_)))
                        || matches!(
                            item.kind(),
                            VaultItemKind::PaymentCard | VaultItemKind::TotpOnly
                        )
                    {
                        return Err(VaultError::Refused.into());
                    }
                    if input.restore_previous_password {
                        match &mut item.payload {
                            VaultPayload::Login(login) => {
                                login
                                    .restore_previous_password()
                                    .map_err(|_| AgentVaultError::NoPreviousPassword)?;
                            }
                            _ => return Err(VaultError::Refused.into()),
                        }
                        outcome = AgentSaveOutcome::Restored;
                    } else if let Some(val) = replacement_value {
                        item.replace_value(val)?;
                        outcome = AgentSaveOutcome::Rotated;
                    } else {
                        outcome = AgentSaveOutcome::Updated;
                    }
                    if !resolved_custom.is_empty() || !input.remove_custom_fields.is_empty() {
                        match &mut item.payload {
                            VaultPayload::Login(login) => {
                                for label in &input.remove_custom_fields {
                                    login.remove_custom_field(label);
                                }
                                for field in resolved_custom {
                                    login.set_custom_field(field.label, field.value)?;
                                }
                            }
                            _ => return Err(VaultError::Refused.into()),
                        }
                    }
                    let checked = (*item).checked()?;
                    if let VaultPayload::Login(login) = &checked.payload {
                        custom_field_labels = login.custom_field_labels();
                    }
                    before_commit().map_err(AgentVaultError::Aborted)?;
                    entry.domain.clone_from(&checked.domain);
                    entry.vault = Some(checked.summary());
                    plain = checked.to_plain()?;
                    unlocked.allow_items()?;
                    (Format::Item, plain.as_slice())
                }
                SealedEntry::RawValue => {
                    if is_never_shared(entry) {
                        return Err(AgentVaultError::NeverShared);
                    }
                    if input.restore_previous_password
                        || !resolved_custom.is_empty()
                        || !input.remove_custom_fields.is_empty()
                    {
                        return Err(VaultError::Refused.into());
                    }
                    let Some(val) = replacement_value else {
                        return Err(VaultError::Refused.into());
                    };
                    before_commit().map_err(AgentVaultError::Aborted)?;
                    outcome = AgentSaveOutcome::Rotated;
                    plain = Zeroizing::new(val.as_str().as_bytes().to_vec());
                    (Format::Value, plain.as_slice())
                }
            };
            entry.rotated_at = Some(goat2_engine_api::rfc3339_ms((self.clock)()));
            let updated = entry.clone();
            unlocked.replace_record(
                format,
                &record,
                bytes,
                || self.write_index(&index),
                || self.put_index_back(&before),
            )?;
            self.record_change(VaultAuditAction::Changed, &updated.id);
            Ok(AgentVaultMutationSummary {
                outcome,
                entry: updated,
                generated,
                generated_length,
                custom_field_labels,
            })
        })
    }

    /// Atomically rolls back a saved login's active password to its most recent entry in
    /// `LoginPayload.previous_passwords`.
    pub fn restore_previous_password_for_agent<E>(
        &self,
        id: Option<&str>,
        name: Option<&str>,
        before_commit: impl Fn() -> Result<(), E>,
    ) -> Result<AgentVaultMutationSummary, AgentVaultError<E>> {
        self.update_for_agent(
            AgentUpdateInput {
                id: id.map(str::to_owned),
                name: name.map(str::to_owned),
                restore_previous_password: true,
                ..Default::default()
            },
            before_commit,
        )
    }

    /// Resolves an agent-safe login field (`password`, `previous-password`, or custom labeled
    /// secondary secret) for exact `site_origin` so the host can mint a one-use `SecretRef`
    /// without exposing plaintext to the agent transcript.
    pub fn resolve_login_field_for_agent<E>(
        &self,
        id: Option<&str>,
        name: Option<&str>,
        site_origin: &str,
        field: &AgentLoginField,
        thread: &ThreadId,
        before_commit: impl Fn() -> Result<(), E>,
    ) -> Result<ResolvedLoginField, AgentVaultError<E>> {
        let canonical_origin =
            normalize_secret_origin(site_origin).ok_or(VaultError::InvalidDomain)?;
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            let held = self.core.hold()?;
            before_commit().map_err(AgentVaultError::Aborted)?;
            let mut index = self.read_index()?;
            let pos = find_login_pos(&index.entries, id, name, Some(&canonical_origin))?;
            let entry = &index.entries[pos];
            let unlocked = self
                .core
                .unlock_to_read(&held)?
                .ok_or(VaultError::Storage)?;
            let SealedEntry::Item(item) = self.open_entry_sealed(&unlocked, entry)? else {
                return Err(VaultError::Refused.into());
            };
            if item.access == Some(VaultAgentAccessPolicy::NeverShare) {
                return Err(AgentVaultError::NeverShared);
            }
            if !goes_without_card(item.access.as_ref()) {
                return Err(AgentVaultError::NeedsApproval);
            }
            if !saved_for_origin(item.domain.as_deref(), &canonical_origin) {
                return Err(AgentVaultError::OtherSite);
            }
            let VaultPayload::Login(login) = &item.payload else {
                return Err(VaultError::Refused.into());
            };
            let extracted = Zeroizing::new(match field {
                AgentLoginField::Password => login.password.as_str().to_owned(),
                AgentLoginField::PreviousPassword => login
                    .previous_password()
                    .ok_or(AgentVaultError::NoPreviousPassword)?
                    .as_str()
                    .to_owned(),
                AgentLoginField::Custom(label) => login
                    .custom_field(label)
                    .ok_or(AgentVaultError::FieldNotFound)?
                    .as_str()
                    .to_owned(),
            });
            before_commit().map_err(AgentVaultError::Aborted)?;
            let resolved = ResolvedLoginField {
                entry_id: entry.id.clone(),
                entry_name: item.name.clone(),
                canonical_origin: canonical_origin.clone(),
                field: field.clone(),
                value: extracted,
            };
            self.record_fill_held(
                &mut index,
                pos,
                &resolved.entry_id,
                thread,
                &canonical_origin,
            )?;
            Ok(resolved)
        })
    }

    /// Atomically verifies the authoritative sealed policy/kind and deletes an agent-deletable
    /// secret under a single vault lock (no intermediate overwrite or second lock acquisition).
    pub fn delete_for_agent<E>(
        &self,
        name: &str,
        before_commit: impl Fn() -> Result<(), E>,
    ) -> Result<ManagedSecretEntry, AgentVaultError<E>> {
        let name = validate_name(name)?;

        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            let held = self.core.hold()?;
            before_commit().map_err(AgentVaultError::Aborted)?;
            let mut index = self.read_index()?;
            let pos = find_listed_by_name_pos(&index.entries, &name).ok_or(VaultError::NotFound)?;
            let entry = &index.entries[pos];
            let record = managed_record(entry);
            let unlocked = self.core.unlock_to_write(&held)?;
            match self.open_entry_sealed(&unlocked, entry)? {
                SealedEntry::Item(item) => {
                    if item.access == Some(VaultAgentAccessPolicy::NeverShare) {
                        return Err(AgentVaultError::NeverShared);
                    }
                    if !is_read_by_name(&item.kind())
                        || matches!(item.access, Some(VaultAgentAccessPolicy::Unknown(_)))
                    {
                        return Err(VaultError::Refused.into());
                    }
                    if !item.name.eq_ignore_ascii_case(&name) {
                        return Err(VaultError::Storage.into());
                    }
                }
                SealedEntry::RawValue => {
                    if is_never_shared(entry) {
                        return Err(AgentVaultError::NeverShared);
                    }
                }
            }
            before_commit().map_err(AgentVaultError::Aborted)?;
            self.core.remove(&held, &record)?;
            let removed = index.entries.remove(pos);
            if self.write_index(&index).is_err() {
                return Err(AgentVaultError::PartlyDeleted);
            }
            if unlocked.commit_generation().is_err() {
                tracing::warn!(
                    "a secret was removed, but an older copy of the vault could still bring it back"
                );
            }
            crate::outbound_egress_guard::remove_vault_entry_fingerprint(&self.dir, &removed.id);
            self.record_change(VaultAuditAction::Deleted, &removed.id);
            Ok(removed)
        })
    }
}

#[cfg(test)]
#[path = "for_agent_tests.rs"]
mod tests;
