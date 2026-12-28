//! `ConnectorService` for declarative connectors: install, load, remove.

use std::collections::BTreeSet;

use goat2_contracts::{
    ConnectorAccountRef, ConnectorHealthStatus, ConnectorManifestRecord, ConnectorOnboardingState,
    ConnectorOrigin, ConnectorPlacement, ConnectorTier, ConnectorTierSpec, ToolApprovalTier,
    is_valid_connector_id,
};
use serde::Deserialize;

use super::import::{ImportPreview, read_archive};
use super::manifest::{ConnectorDefinition, ToolEffect};
use super::net::NetError;
use super::store::{Connector, PackageSource};
use super::validate::{Author, validate, validate_endpoint, validate_secrets};
use super::{Gate, Refusal, builtin};
use crate::policy::D5Peek;
use crate::provenance::TurnProvenance;
use crate::registry::RegistryError;
use crate::tool_policy::{ToolCallContext, effective_approval_tier};
use crate::{ConnectorService, catalog};

/// What a person fills in to install one of GOAT's own definitions.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemplateConfig {
    #[serde(default)]
    pub connector_id: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    /// Sends the API key in this header in place of `Authorization: Bearer`.
    #[serde(default)]
    pub api_key_header: Option<String>,
    /// Microsoft Entra tenant: `common`, `organizations`, `consumers` or a tenant ID.
    #[serde(default)]
    pub tenant: Option<String>,
}

/// Why an installed declarative connector cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DeclarativeError {
    #[error("The files of this connector are missing. Remove it and install it again.")]
    Missing,
    #[error(
        "The files of this connector changed after it was installed. Remove it and install it again."
    )]
    Changed,
    #[error("This connector has no such secret.")]
    UnknownSecret,
}

impl DeclarativeError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Missing => "connector_package_missing",
            Self::Changed => "connector_package_changed",
            Self::UnknownSecret => "unknown_secret_slot",
        }
    }
}

/// ID beginnings that read as GOAT's own or as a provider with rules of its own.
const RESERVED_ID_WORDS: [&str; 5] = ["goat", "google", "gmail", "microsoft", "outlook"];

impl ConnectorService {
    /// The verified definition of a declarative connector, or `None` for every other connector.
    ///
    /// The package must pass the rules again, match the surface hash in the record, and have the record's address. A
    /// secret or token is only read after this.
    pub fn declarative_connector(&self, id: &str) -> Result<Option<Connector>, DeclarativeError> {
        let Some(record) = self.registry.get(id) else {
            return Ok(None);
        };
        if record.tier != ConnectorTier::Tier2Declarative {
            return Ok(None);
        }
        let connector = self
            .packages
            .read(id)
            .map_err(|_| DeclarativeError::Changed)?
            .ok_or(DeclarativeError::Missing)?;
        let record_url = match &record.spec {
            ConnectorTierSpec::Mcp { url: Some(url), .. } => url.as_str(),
            _ => return Err(DeclarativeError::Changed),
        };
        let agreed = record
            .consented_surface_hash
            .as_deref()
            .unwrap_or(&record.surface_hash);
        let definition = &connector.definition;
        let intact = definition.id == id
            && definition.base_url == record_url
            && connector.source.preset() == record.catalog_preset_id.as_deref()
            && connector.surface_hash() == agreed
            && validate(
                definition,
                connector.source.author(),
                self.declarative.network().guard(),
            )
            .is_ok();
        if intact {
            Ok(Some(connector))
        } else {
            Err(DeclarativeError::Changed)
        }
    }

    /// The name `slot` is stored under. A declared secret belongs to one installation; the OAuth client of a sign-in
    /// keeps the name every connector uses.
    pub fn vault_key(&self, id: &str, slot: &str) -> Result<String, DeclarativeError> {
        let shared = format!("connector-vault-{id}-{slot}");
        match self.declarative_connector(id)? {
            None => Ok(shared),
            Some(connector) if connector.definition.secrets.iter().any(|s| s.name == slot) => {
                Ok(connector.vault_key(slot))
            }
            Some(connector)
                if connector.definition.auth.is_oauth()
                    && matches!(slot, "oauth_client_id" | "oauth_client_secret") =>
            {
                Ok(shared)
            }
            Some(_) => Err(DeclarativeError::UnknownSecret),
        }
    }

    /// Whether a bot's call of this tool would be held or refused by its tier.
    pub fn tool_needs_person(
        &self,
        id: &str,
        account_id: &str,
        bot_id: &str,
        tool_name: &str,
    ) -> bool {
        let (url, preset) = self.connector_context(id);
        let tier = effective_approval_tier(&ToolCallContext {
            connector_id: id,
            upstream_url: url.as_deref(),
            catalog_preset_id: preset.as_deref(),
            account_id,
            bot_id: Some(bot_id),
            tool_name,
            destructive_hint: None,
            peek: &D5Peek::Unconstrained,
            matching_receipt: false,
            tiers: &self.tool_tiers,
            allows: &self.bot_read_only_allows,
            provenance: &TurnProvenance::default(),
            auto_review: None,
        });
        !matches!(tier, None | Some(ToolApprovalTier::AlwaysAllow))
    }

    /// Records the tools of a declarative connector as verified together with any billable/credit-
    /// spend tool markers observed in each tool's listing/inputSchema. It becomes connected once a
    /// person agreed to them.
    pub fn record_declarative_surface(
        &self,
        connector: &Connector,
        account_id: Option<&str>,
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let billable: Vec<String> = connector
            .definition
            .tools
            .iter()
            .filter_map(|tool| {
                let listed = tool.listing();
                crate::policy::ExternalSendLabeler::is_marked_credit_or_billable_spend(
                    listed.get("annotations"),
                    Some(&listed),
                )
                .then(|| tool.name.clone())
            })
            .collect();
        self.record_observed_tools_with_billable_for_account(
            &connector.definition.id,
            account_id,
            &connector.surface(),
            billable,
            &[connector.host()],
        )
    }

    /// Checks a package and shows what it would add. `taken` are the names of configured MCP servers.
    pub async fn preview_package(
        &self,
        bytes: &[u8],
        taken: &BTreeSet<String>,
    ) -> Result<ImportPreview, Refusal> {
        let (connector, sha256) = self.check_package(bytes, taken).await?;
        Ok(ImportPreview::new(&connector, sha256))
    }

    /// Installs the package a person saw as `expected_sha256`, which is their consent to its tools.
    pub async fn install_package(
        &self,
        bytes: &[u8],
        expected_sha256: &str,
        taken: &BTreeSet<String>,
    ) -> Result<ConnectorManifestRecord, Refusal> {
        let (connector, sha256) = self.check_package(bytes, taken).await?;
        if sha256 != expected_sha256 {
            return Err(Refusal::new(
                Gate::Commit,
                "package_not_reviewed",
                "This is not the package that was shown. Look at it again before installing.",
            ));
        }
        self.commit(connector, taken, true)
    }

    async fn check_package(
        &self,
        bytes: &[u8],
        taken: &BTreeSet<String>,
    ) -> Result<(Connector, String), Refusal> {
        let (definition, sha256) = read_archive(bytes)?;
        self.check_identity(&definition, None, taken)?;
        self.check_endpoint(&definition, Author::Person).await?;
        validate_secrets(&definition)?;
        let source = PackageSource::Archive {
            sha256: sha256.clone(),
        };
        Ok((Connector::new(source, definition), sha256))
    }

    /// Installs one of GOAT's own definitions.
    pub fn install_builtin(
        &self,
        preset: &str,
        config: &TemplateConfig,
        taken: &BTreeSet<String>,
    ) -> Result<ConnectorManifestRecord, Refusal> {
        let (source, definition) = builtin::definition(preset, config)?;
        validate(
            &definition,
            source.author(),
            self.declarative.network().guard(),
        )?;
        self.check_identity(&definition, Some(preset), taken)?;
        self.commit(Connector::new(source, definition), taken, false)
    }

    /// Gate 4.
    fn check_identity(
        &self,
        definition: &ConnectorDefinition,
        preset: Option<&str>,
        taken: &BTreeSet<String>,
    ) -> Result<(), Refusal> {
        let refuse = |code, message: &str| Err(Refusal::new(Gate::Identity, code, message));
        let id = definition.id.as_str();
        if !is_valid_connector_id(id) {
            return refuse("invalid_id", "The ID is not valid.");
        }
        if preset != Some(id) {
            let reserved = catalog::find_catalog_entry(id).is_some()
                || id.split('-').any(|word| RESERVED_ID_WORDS.contains(&word));
            if reserved {
                return refuse("reserved_id", "This ID belongs to a connector of GOAT.");
            }
            let name = definition.display_name.trim().to_lowercase();
            if catalog::starter_catalog().iter().any(|entry| {
                Some(entry.id.as_str()) != preset && entry.display_name.to_lowercase() == name
            }) {
                return refuse("reserved_name", "This name belongs to a connector of GOAT.");
            }
        }
        if self.registry.get(id).is_some() || self.registry.is_corrupt(id) {
            return refuse(
                "already_installed",
                "A connector with this ID is installed. Remove it first.",
            );
        }
        if taken.contains(id) {
            return refuse(
                "name_in_use",
                "An MCP server with this name is configured. Rename or remove it first.",
            );
        }
        Ok(())
    }

    /// Gate 5, with the address the name has right now. It is checked again on every call.
    async fn check_endpoint(
        &self,
        definition: &ConnectorDefinition,
        author: Author<'_>,
    ) -> Result<(), Refusal> {
        let network = self.declarative.network();
        validate_endpoint(definition, author, network.guard())?;
        let refused = |e: NetError| Refusal::new(Gate::Endpoint, e.code(), e.to_string());
        let url = url::Url::parse(&definition.base_url).map_err(|_| refused(NetError::Invalid))?;
        network.addresses(&url).await.map(drop).map_err(refused)
    }

    /// Gate 7: everything an earlier connector of this ID left is cleared, then the package, then its approval rules,
    /// and last the record, which is what makes the connector exist.
    fn commit(
        &self,
        connector: Connector,
        taken: &BTreeSet<String>,
        reviewed: bool,
    ) -> Result<ConnectorManifestRecord, Refusal> {
        let _one_at_a_time = self.install_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.check_identity(&connector.definition, connector.source.preset(), taken)?;
        let id = connector.definition.id.clone();
        let failed = |e: String| {
            tracing::warn!(connector = %id, error = %e, "a connector package could not be installed");
            Refusal::new(
                Gate::Commit,
                "not_saved",
                "The connector could not be saved. Nothing was installed.",
            )
        };
        let done = (|| {
            self.forget_connector_state(&id)?;
            self.packages.write(&connector).map_err(|e| e.to_string())?;
            if connector.source.author() == Author::Person {
                self.ask_before_changes(&connector)?;
            }
            self.registry
                .insert_new(record_for(&connector, reviewed))
                .map_err(|e| e.to_string())
        })();
        done.map_err(|error| {
            for undo in [
                self.packages.remove(&id).map_err(|e| e.to_string()),
                self.forget_connector_state(&id),
            ] {
                if let Err(e) = undo {
                    tracing::warn!(connector = %id, error = %e, "a failed install left something behind");
                }
            }
            failed(error)
        })
    }

    /// Every tool that is not a read starts with "needs approval". The person can change that in the tool list.
    fn ask_before_changes(&self, connector: &Connector) -> Result<(), String> {
        let definition = &connector.definition;
        for tool in definition
            .tools
            .iter()
            .filter(|t| t.effect != ToolEffect::Read)
        {
            self.tool_tiers
                .set_tier(
                    &definition.id,
                    &tool.name,
                    Some(ToolApprovalTier::NeedsApproval),
                    Some(&definition.base_url),
                    connector.source.preset(),
                    Self::now_ms(),
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Drops what is saved for `id` outside of its record: tool tiers, read-only allows, grants, receipts, open
    /// approvals, held sends and cached tools.
    pub fn forget_connector_state(&self, id: &str) -> Result<(), String> {
        {
            let mut cache = self
                .tool_meta_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            cache.retain(|(connector, _), _| connector != id);
            crate::persist_billable_tools(&self.data_dir, &cache);
        }
        self.pending_draft_dispatches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, dispatch| dispatch.server != id);
        self.draft_send_receipts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(connector, ..), _| connector != id);
        self.approvals.forget_connector(id);
        self.standing_grants
            .forget_connector(id)
            .map_err(|e| e.to_string())?;
        self.tool_tiers
            .forget_connector(id)
            .map_err(|e| e.to_string())?;
        self.bot_read_only_allows
            .forget_connector(id)
            .map_err(|e| e.to_string())
    }

    /// Removes the record of a declarative connector first, then its package and saved state.
    pub fn remove_declarative(&self, id: &str) -> Result<bool, RegistryError> {
        let _one_at_a_time = self.install_lock.lock().unwrap_or_else(|e| e.into_inner());
        let removed = self.registry.remove(id)?;
        self.packages
            .remove(id)
            .map_err(|e| RegistryError::Io(e.to_string()))?;
        self.forget_connector_state(id).map_err(RegistryError::Io)?;
        Ok(removed)
    }
}

fn record_for(connector: &Connector, reviewed: bool) -> ConnectorManifestRecord {
    let definition = &connector.definition;
    let surface_hash = connector.surface_hash();
    let oauth = definition.auth.is_oauth();
    let waits = oauth || definition.auth.secret().is_some();
    let detail = definition
        .secrets
        .first()
        .map(|slot| format!("Add the secret '{}' ({}) to finish.", slot.name, slot.label));
    ConnectorManifestRecord {
        id: definition.id.clone(),
        display_name: definition.display_name.clone(),
        tier: ConnectorTier::Tier2Declarative,
        origin: match connector.source {
            PackageSource::Archive { .. } => ConnectorOrigin::ImportedArchive,
            _ => ConnectorOrigin::Catalog,
        },
        placement: ConnectorPlacement::RemoteUrl,
        enabled: true,
        onboarding_state: if waits {
            ConnectorOnboardingState::NeedsAuth
        } else {
            ConnectorOnboardingState::Verifying
        },
        accounts: Vec::<ConnectorAccountRef>::new(),
        custom_instructions: None,
        consented_surface_hash: reviewed.then(|| surface_hash.clone()),
        surface_hash,
        health: if waits {
            ConnectorHealthStatus::NeedsAuth
        } else {
            ConnectorHealthStatus::Healthy
        },
        health_detail: detail,
        // The gateway serves it as an MCP server, and this is the form every client knows how to show and sign in.
        spec: ConnectorTierSpec::Mcp {
            transport: "http".to_owned(),
            url: Some(definition.base_url.clone()),
            command: None,
            args: Vec::new(),
            oauth_supported: oauth,
            byo_client_id_supported: oauth,
            requires_macos_automation: false,
            requires_draft_to_send_approval: definition
                .tools
                .iter()
                .any(|t| t.effect == ToolEffect::EmailDraftSend),
        },
        catalog_preset_id: connector.source.preset().map(str::to_owned),
    }
}
