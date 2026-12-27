//! The Google Workspace AI-transfer policy of a host's provider sign-ins, host free. Only digests
//! leave this module, never a key, a token or an email.

use std::collections::{BTreeMap, BTreeSet};

use goat2_contracts::{
    BotProfile, BotRole, GoogleAiTransferPolicy, GoogleAiTransferPolicyState, GoogleWorkspaceData,
    HostSettings, LogEvent, ModelSelection, ThreadId,
};
use goat2_host_connectors::ConnectorService;
use goat2_host_connectors::google_ai_transfer::{
    GeminiKeyUse, KnownServers, TransferConsentStore, TransferDecision, TransferStoreError,
    TransferSubject, WORKSPACE_CONNECTORS, classify, connectors_in_line, decide,
    workspace_connectors_of, workspace_connectors_of_config, workspace_connectors_of_input,
};
use goat2_host_engines::providers::Providers;
use goat2_host_engines::providers::transfer_facts::{GeminiKey, TransferFacts};
use goat2_host_store::ThreadStore;
use serde_json::{Value, json};

use crate::api::{TransferCommandError, TransferStates};

/// Voice and media keys by the id clients see and consent to.
const KEYED_RECEIVERS: [&str; 7] = [
    "live-voice:openai",
    "live-voice:gemini",
    "live-voice:xai",
    "live-voice:elevenlabs",
    "media-gen:openai",
    "media-gen:gemini",
    "media-gen:xai",
];

/// Why Google Workspace data may not go to a provider now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferRefusal {
    Blocked {
        reason: Option<String>,
    },
    ConsentRequired {
        connectors: BTreeSet<String>,
    },
    /// The person agreed for another account, plan or key of this provider.
    FingerprintStale,
    /// The host could not check, so it does not send.
    Unavailable,
}

impl TransferRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Blocked { .. } => goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
            Self::ConsentRequired { .. } => goat2_contracts::GOOGLE_AI_TRANSFER_CONSENT_REQUIRED,
            Self::FingerprintStale => goat2_contracts::GOOGLE_AI_TRANSFER_FINGERPRINT_STALE,
            Self::Unavailable => goat2_contracts::GOOGLE_AI_TRANSFER_UNAVAILABLE,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Blocked { .. } => "This AI account cannot receive Google Workspace data. Choose another provider for this chat.".into(),
            Self::ConsentRequired { .. } => "This AI account needs permission to receive Google Workspace data. Review App Connections or open a new chat without this history.".into(),
            Self::FingerprintStale => "The AI account, plan or key changed since you allowed Google Workspace data. Review App Connections or open a new chat without this history.".into(),
            Self::Unavailable => "GOAT could not check whether Google Workspace data may go to this AI account. Try again.".into(),
        }
    }
}

/// The provider sign-in a live engine session really uses, recorded when a turn starts. Tool calls are
/// checked against it, since the thread's card can already name another model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferReceiver {
    pub process_generation: u64,
    pub selection: ModelSelection,
    /// The sign-in's fingerprint when the session started.
    pub fingerprint: Option<String>,
}

impl From<TransferRefusal> for crate::api::SurfaceResult {
    fn from(refusal: TransferRefusal) -> Self {
        let code = match refusal {
            TransferRefusal::Unavailable => crate::api::ErrorCode::Unavailable,
            _ => crate::api::ErrorCode::PermissionDenied,
        };
        let retry = refusal == TransferRefusal::Unavailable;
        Self::err(code, refusal.code(), refusal.message(), retry)
    }
}

impl From<TransferRefusal> for goat2_contracts::CommandError {
    fn from(refusal: TransferRefusal) -> Self {
        use goat2_contracts::AgentSurfaceErrorCode as Code;
        Self {
            code: match refusal {
                TransferRefusal::Unavailable => Code::Unavailable,
                TransferRefusal::FingerprintStale => Code::Conflict,
                _ => Code::PermissionDenied,
            },
            reason: refusal.code().to_owned(),
            message: refusal.message(),
            retryable: refusal == TransferRefusal::Unavailable,
            details: match &refusal {
                TransferRefusal::Blocked {
                    reason: Some(reason),
                } => Some(json!({ "reason": reason })),
                _ => None,
            },
        }
    }
}

fn preset_of(svc: Option<&ConnectorService>, name: &str) -> Option<String> {
    svc?.registry.get(name)?.catalog_preset_id
}

/// The connectors a server about to be saved stands for. Empty when it is saved switched off.
pub fn input_connectors(
    svc: Option<&ConnectorService>,
    name: &str,
    server: &goat2_contracts::McpServerInput,
) -> WorkspaceSet {
    let found = workspace_connectors_of_input(name, preset_of(svc, name).as_deref(), server);
    found.into_iter().map(str::to_owned).collect()
}

/// The connectors a saved server stands for, switched on or off.
pub fn saved_connectors(
    settings: &HostSettings,
    svc: Option<&ConnectorService>,
    name: &str,
) -> WorkspaceSet {
    let Some(config) = settings.mcp_servers.get(name) else {
        return WorkspaceSet::new();
    };
    let found = workspace_connectors_of_config(name, preset_of(svc, name).as_deref(), config);
    found.into_iter().map(str::to_owned).collect()
}

/// Turns facts into a keyed digest; None when the host has no durable private key store.
pub type Digest<'a> = &'a dyn Fn(&Value) -> Option<String>;

fn paid_key_digest(digest: Digest<'_>, instance_id: &str, facts: &TransferFacts) -> Option<String> {
    let GeminiKey::Exact(key) = &facts.gemini_key else {
        return None;
    };
    digest(&json!(["google-ai-transfer/paid-key/v1", instance_id, key]))
}

/// The state of one provider instance, for the model about to run when it is known.
fn state_of(
    instance_id: &str,
    model: Option<&str>,
    facts: &TransferFacts,
    digest: Digest<'_>,
    store: &TransferConsentStore,
) -> GoogleAiTransferPolicyState {
    let paid_key = paid_key_digest(digest, instance_id, facts);
    let class = classify(&TransferSubject {
        driver: &facts.driver,
        vendor: facts.vendor.as_deref(),
        auth_kind: facts.auth_kind.as_deref(),
        plan: facts.plan.as_deref(),
        custom_endpoint: facts.custom_endpoint,
        key_override: facts.key_override,
        model,
        gemini_key: match &facts.gemini_key {
            GeminiKey::None => GeminiKeyUse::None,
            GeminiKey::NotRuledOut => GeminiKeyUse::NotRuledOut,
            GeminiKey::Unreadable => GeminiKeyUse::Present {
                readable: false,
                attested: false,
            },
            GeminiKey::Exact(_) => GeminiKeyUse::Present {
                readable: paid_key.is_some(),
                attested: paid_key
                    .as_deref()
                    .is_some_and(|key| store.is_paid_key(instance_id, key)),
            },
        },
        verified_local_runtime: false,
    });
    let attested = class.paid_gemini_key_attested;
    let account_id = facts.identity.as_ref().and_then(|identity| {
        digest(&json!([
            "google-ai-transfer/account/v1",
            facts.driver,
            identity
        ]))
    });
    // Without a known account there is nothing to bind a consent to.
    let fingerprint = account_id.as_ref().and_then(|account| {
        digest(&json!([
            "google-ai-transfer/fingerprint/v1",
            instance_id,
            facts.driver,
            account,
            facts.auth_kind,
            facts.plan,
            facts.custom_endpoint,
            facts.key_override,
            attested
        ]))
    });
    // The statement names a fingerprint, so without one it cannot be made.
    let can_attest = class.can_attest_paid_gemini_key && fingerprint.is_some();
    GoogleAiTransferPolicyState {
        policy: class.policy,
        provider_id: Some(facts.driver.clone()),
        provider_instance_id: Some(instance_id.to_owned()),
        account_id,
        plan_tier: facts.plan.clone().or_else(|| facts.auth_kind.clone()),
        fingerprint,
        reason: class.reason.map(str::to_owned),
        can_attest_paid_gemini_key: can_attest.then_some(true),
        paid_gemini_key_attested: can_attest.then_some(attested),
    }
}

/// Why a Google Workspace app may not be connected now. The person must have agreed for an AI set up
/// here. A local model counts only when it is in use, since nobody agreed to anything for it.
fn connect_refusal(
    data: &WorkspaceSet,
    in_use: &[GoogleAiTransferPolicyState],
    set_up: &[GoogleAiTransferPolicyState],
    store: &TransferConsentStore,
) -> Option<TransferRefusal> {
    let refusal = |state: &GoogleAiTransferPolicyState| match decide(state, data, store) {
        TransferDecision::Allowed => None,
        TransferDecision::Blocked { reason } => Some(TransferRefusal::Blocked { reason }),
        TransferDecision::ConsentRequired { connectors } => {
            let instance = state.provider_instance_id.as_deref().unwrap_or_default();
            let print = state.fingerprint.as_deref().unwrap_or_default();
            let stale = connectors
                .iter()
                .any(|c| store.has_stale_consent(c, instance, print));
            Some(if stale {
                TransferRefusal::FingerprintStale
            } else {
                TransferRefusal::ConsentRequired { connectors }
            })
        }
    };
    let agreed = |state: &GoogleAiTransferPolicyState| {
        state.policy != GoogleAiTransferPolicy::LocalOnly && refusal(state).is_none()
    };
    if set_up.iter().any(agreed) {
        return None;
    }
    let mut refusals = Vec::new();
    for state in in_use {
        refusals.push(refusal(state)?);
    }
    // The one the person can settle comes first.
    refusals
        .into_iter()
        .min_by_key(|refusal| match refusal {
            TransferRefusal::FingerprintStale => 0,
            TransferRefusal::ConsentRequired { .. } => 1,
            _ => 2,
        })
        .or(Some(TransferRefusal::Unavailable))
}

fn set_consent(
    states: &BTreeMap<String, GoogleAiTransferPolicyState>,
    store: &TransferConsentStore,
    connector_id: &str,
    fingerprint: &str,
    consented: bool,
    now_ms: i64,
) -> Result<GoogleAiTransferPolicyState, TransferCommandError> {
    if !WORKSPACE_CONNECTORS.contains(&connector_id) {
        return Err(TransferCommandError::InvalidConnector);
    }
    let (instance_id, state) = states
        .iter()
        .find(|(_, s)| s.fingerprint.as_deref() == Some(fingerprint) && !fingerprint.is_empty())
        .ok_or(TransferCommandError::FingerprintStale)?;
    if consented && state.policy == GoogleAiTransferPolicy::FreeGeminiBlocked {
        return Err(TransferCommandError::Blocked(state.reason.clone()));
    }
    store
        .set_consent(connector_id, instance_id, fingerprint, consented, now_ms)
        .map_err(store_error)?;
    Ok(state.clone())
}

fn store_error(error: TransferStoreError) -> TransferCommandError {
    match error {
        TransferStoreError::InvalidField(_) => TransferCommandError::InvalidConnector,
        TransferStoreError::Unavailable => TransferCommandError::Unavailable,
    }
}

/// What the policy is read from: the provider sign-ins, the stored answers, and the host's private
/// key stores behind two closures.
pub struct TransferPolicy<'a> {
    pub connectors: &'a ConnectorService,
    pub providers: &'a Providers,
    pub digest: Digest<'a>,
    /// The stored voice and media key of a vendor.
    pub vendor_key: &'a dyn Fn(&str) -> Option<String>,
}

impl TransferPolicy<'_> {
    /// The facts of a provider instance, or of a voice or media key by its reserved id.
    fn facts(&self, id: &str) -> Option<TransferFacts> {
        match id.split_once(':').filter(|_| KEYED_RECEIVERS.contains(&id)) {
            // Media and voice read the same stored keys.
            Some((driver, vendor)) => {
                (self.vendor_key)(vendor).map(|key| TransferFacts::of_key(driver, vendor, &key))
            }
            None => self.providers.transfer_facts(id),
        }
    }

    /// None when there is no such instance or key.
    pub fn state(&self, id: &str, model: Option<&str>) -> Option<GoogleAiTransferPolicyState> {
        let store = &self.connectors.transfer_consents;
        Some(state_of(id, model, &self.facts(id)?, self.digest, store))
    }

    /// Why data of these connectors may not go to the selected provider now.
    pub fn refusal(
        &self,
        data: &WorkspaceSet,
        selection: &ModelSelection,
    ) -> Option<TransferRefusal> {
        let Some(state) = self.state(selection.instance_id.as_str(), Some(&selection.model)) else {
            return Some(TransferRefusal::Unavailable);
        };
        match decide(&state, data, &self.connectors.transfer_consents) {
            TransferDecision::Allowed => None,
            TransferDecision::Blocked { reason } => Some(TransferRefusal::Blocked { reason }),
            TransferDecision::ConsentRequired { connectors } => {
                Some(TransferRefusal::ConsentRequired { connectors })
            }
        }
    }

    fn per_provider(&self) -> BTreeMap<String, GoogleAiTransferPolicyState> {
        self.providers
            .instance_ids()
            .into_iter()
            .filter(|id| self.providers.instance(id).is_some_and(|i| i.enabled))
            // Without a stored key a voice or media id has no receiver to answer for.
            .chain(KEYED_RECEIVERS.map(str::to_owned))
            .filter_map(|id| {
                let state = self.state(&id, None)?;
                Some((id, state))
            })
            .collect()
    }

    pub fn states(&self, bots: &[BotProfile]) -> TransferStates {
        let per_provider = self.per_provider();
        let of_bot = |bot: &BotProfile| {
            let selection = &bot.default_model_selection;
            self.state(selection.instance_id.as_str(), Some(&selection.model))
        };
        let default = bots
            .iter()
            .find(|bot| bot.role == BotRole::Main)
            .and_then(of_bot)
            .or_else(|| {
                let ids = self.providers.instance_ids();
                ids.iter().find_map(|id| per_provider.get(id).cloned())
            });
        TransferStates {
            default,
            per_bot: bots
                .iter()
                .filter_map(|bot| Some((bot.bot_id.as_str().to_owned(), of_bot(bot)?)))
                .collect(),
            per_provider,
        }
    }

    /// Why an app with data of these connectors may not be connected now.
    pub fn connect_refusal(
        &self,
        data: &WorkspaceSet,
        bots: &[BotProfile],
    ) -> Option<TransferRefusal> {
        let states = self.states(bots);
        let in_use: Vec<_> = states
            .default
            .into_iter()
            .chain(states.per_bot.into_values())
            .collect();
        let set_up: Vec<_> = states.per_provider.into_values().collect();
        connect_refusal(data, &in_use, &set_up, &self.connectors.transfer_consents)
    }

    /// Answers with the state after the change, as the next command does.
    pub fn consent(
        &self,
        connector_id: &str,
        fingerprint: &str,
        consented: bool,
    ) -> Result<GoogleAiTransferPolicyState, TransferCommandError> {
        set_consent(
            &self.per_provider(),
            &self.connectors.transfer_consents,
            connector_id,
            fingerprint,
            consented,
            ConnectorService::now_ms(),
        )
    }

    pub fn attest_paid_key(
        &self,
        instance_id: &str,
        fingerprint: &str,
        attested: bool,
    ) -> Result<GoogleAiTransferPolicyState, TransferCommandError> {
        // One read of the settings: the fingerprint checked and the key saved are the same key.
        let facts = self
            .facts(instance_id)
            .ok_or(TransferCommandError::UnknownProvider)?;
        // Without the private key store nothing can be digested.
        (self.digest)(&Value::Null).ok_or(TransferCommandError::Unavailable)?;
        set_paid_key(
            instance_id,
            &facts,
            self.digest,
            &self.connectors.transfer_consents,
            fingerprint,
            attested,
            ConnectorService::now_ms(),
        )
    }
}

fn set_paid_key(
    instance_id: &str,
    facts: &TransferFacts,
    digest: Digest<'_>,
    store: &TransferConsentStore,
    fingerprint: &str,
    attested: bool,
    now_ms: i64,
) -> Result<GoogleAiTransferPolicyState, TransferCommandError> {
    let key = paid_key_digest(digest, instance_id, facts)
        .ok_or(TransferCommandError::KeyNotAttestable)?;
    let current = state_of(instance_id, None, facts, digest, store).fingerprint;
    if fingerprint.is_empty() || current.as_deref() != Some(fingerprint) {
        return Err(TransferCommandError::FingerprintStale);
    }
    store
        .set_paid_key(instance_id, &key, attested, now_ms)
        .map_err(store_error)?;
    Ok(state_of(instance_id, None, facts, digest, store))
}

/// The set could not be read or saved. Callers refuse the transfer, never assume it is clean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaintUnavailable;

/// The Google Workspace connectors whose data something holds.
pub type WorkspaceSet = BTreeSet<String>;

/// The log line that adds these connectors to a thread's set.
pub fn workspace_data_event(connectors: &WorkspaceSet, history_checked: bool) -> LogEvent {
    LogEvent::GoogleWorkspaceData(GoogleWorkspaceData {
        connectors: connectors.iter().cloned().collect(),
        history_checked,
    })
}

type DeliveryTime = chrono::DateTime<chrono::Utc>;

/// Only compare times assigned by this host. A checkpoint, a gap, a missing timestamp
/// or a clock reversal makes the whole log unsuitable for excluding later calls.
fn delivery_times(lines: &[goat2_contracts::LogLine]) -> Option<Vec<DeliveryTime>> {
    if !matches!(lines.first()?.event, LogEvent::ThreadCreated(_)) {
        return None;
    }
    let mut times = Vec::with_capacity(lines.len());
    let mut runs = BTreeSet::new();
    for (i, line) in lines.iter().enumerate() {
        match &line.event {
            LogEvent::Checkpoint(_) => return None,
            LogEvent::RunStarted(run) if !runs.insert(run.run_id.as_str()) => return None,
            _ => {}
        }
        let at = chrono::DateTime::parse_from_rfc3339(&line.at)
            .ok()?
            .to_utc();
        if line.seq != i as u64 + 1 || times.last().is_some_and(|prev| *prev > at) {
            return None;
        }
        times.push(at);
    }
    Some(times)
}

/// Looks through a thread older than the recorded set, with the threads its content came from.
pub fn scan_workspace_data(
    store: &dyn ThreadStore,
    known: &KnownServers,
    connectors: Option<&ConnectorService>,
    id: &ThreadId,
) -> Result<WorkspaceSet, TaintUnavailable> {
    let mut found = WorkspaceSet::new();
    // A later delivery may carry more data from the same sender. Visit the widest
    // boundary first so cycles and repeated messages don't rescan a sender's log.
    let mut seen = BTreeSet::new();
    let all = DeliveryTime::MAX_UTC;
    let mut waiting = std::collections::BinaryHeap::from([(all, id.as_str().to_owned())]);
    while let Some((through, key)) = waiting.pop() {
        if !seen.insert(key.clone()) {
            continue;
        }
        let id = ThreadId::from(key.as_str());
        let Some(card) = store.card(&id) else {
            continue;
        };
        let recorded = store
            .fold(&id)
            .and_then(|fold| fold.google_workspace_connectors);
        if let Some(recorded) = &recorded
            && (through == all || recorded.is_empty())
        {
            found.extend(recorded.iter().cloned());
            continue;
        }
        // Calls the gateway let through before this policy, whatever is left of their rows.
        let called = connectors.map(|svc| svc.google_access.called_by(&id));
        found.extend(called.into_iter().flatten().map(str::to_owned));
        let lines = store.read_after(&id, 0).map_err(|_| TaintUnavailable)?;
        let times = delivery_times(&lines).filter(|times| times[0] <= through);
        // A whole-history scan cache has no timestamp for individual sources. Only
        // narrow it for a legacy sender with no earlier runs or inherited history,
        // and only for calls observed before the cache was written. Explicit access
        // notes, initial sets and gateway audit records remain authoritative.
        let isolated = card.parent.is_none()
            && card.side_chat_of.is_none()
            && card.forked_from.is_none()
            && times.as_ref().is_some_and(|times| {
                lines.iter().zip(times).all(|(line, at)| match &line.event {
                    LogEvent::ChildReported(_) => false,
                    LogEvent::InputAccepted(input) => input.sender_thread_id.is_none(),
                    LogEvent::RunStarted(_) | LogEvent::ItemCompleted(_) => *at > through,
                    _ => true,
                })
            });
        let mut later_runs = BTreeSet::new();
        let mut later_sources = WorkspaceSet::new();
        let mut explained = WorkspaceSet::new();
        for (i, line) in lines.iter().enumerate() {
            let at = times.as_ref().map(|times| times[i]);
            if at.is_some_and(|at| at > through) {
                match &line.event {
                    LogEvent::RunStarted(run) => {
                        later_runs.insert(run.run_id.as_str());
                    }
                    // A completion time alone is insufficient: a running tool may
                    // already have supplied data when the message was delivered.
                    LogEvent::ItemCompleted(item) if later_runs.contains(item.run_id.as_str()) => {
                        if isolated {
                            later_sources.extend(connectors_in_line(line, known));
                        }
                        continue;
                    }
                    LogEvent::GoogleWorkspaceData(note) if isolated && note.history_checked => {
                        for source in &note.connectors {
                            if later_sources.contains(source) {
                                explained.insert(source.clone());
                            } else {
                                found.insert(source.clone());
                            }
                        }
                        continue;
                    }
                    LogEvent::InputAccepted(_) => continue,
                    _ => {}
                }
            }
            found.extend(connectors_in_line(line, known));
            // Content that came from another thread leaves no tool call here.
            match &line.event {
                LogEvent::ChildReported(report) => {
                    waiting.push((through, report.child_thread_id.as_str().to_owned()));
                }
                LogEvent::InputAccepted(input) => {
                    if let Some(sender) = &input.sender_thread_id {
                        waiting.push((through.min(at.unwrap_or(all)), sender.as_str().to_owned()));
                    }
                }
                _ => {}
            }
        }
        if let Some(recorded) = recorded {
            found.extend(recorded.into_iter().filter(|s| !explained.contains(s)));
        }
        for source in [
            card.forked_from.map(|from| from.thread_id),
            card.side_chat_of,
            card.parent.map(|parent| parent.thread_id),
        ]
        .into_iter()
        .flatten()
        {
            waiting.push((through, source.as_str().to_owned()));
        }
    }
    Ok(found)
}

/// Configured servers that point at Google Workspace, whatever they are called.
pub fn known_workspace_servers(
    settings: &HostSettings,
    connectors: Option<&ConnectorService>,
) -> KnownServers {
    settings
        .mcp_servers
        .iter()
        .filter_map(|(name, config)| {
            let preset = connectors
                .and_then(|svc| svc.registry.get(name))
                .and_then(|record| record.catalog_preset_id);
            let set = workspace_connectors_of_config(name, preset.as_deref(), config);
            (!set.is_empty()).then(|| (name.clone(), set))
        })
        .collect()
}

/// The Google Workspace connectors the MCP server `server` stands for.
pub fn connectors_of_server(known: &KnownServers, server: &str) -> WorkspaceSet {
    let connectors = known
        .get(server)
        .cloned()
        .unwrap_or_else(|| workspace_connectors_of(server, None, None));
    connectors.into_iter().map(str::to_owned).collect()
}

/// Matches Codex (`<server>.<tool>`), Claude (`mcp__<server>__<tool>`), Gemini
/// (`mcp_<server>_<tool>`), and OpenCode (`<server>_<tool>`, including hyphen-to-underscore
/// server sanitization).
pub fn names_configured_server(tool_name: &str, server: &str) -> bool {
    if server.is_empty() {
        return false;
    }
    let opencode_matches = |prefix: &str| {
        tool_name
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix('_'))
            .is_some_and(|tool| !tool.is_empty())
    };
    if goat2_host_diagnostics::mcp_telemetry::names_server(tool_name, server)
        || opencode_matches(server)
    {
        return true;
    }
    if server.contains('-') {
        let underscored = server.replace('-', "_");
        return opencode_matches(&underscored);
    }
    false
}

#[cfg(test)]
#[path = "google_ai_transfer_tests.rs"]
mod tests;
