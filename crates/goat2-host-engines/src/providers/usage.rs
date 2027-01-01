//! Rate-limit usage per provider instance and account: recording it from probes, sessions and
//! routes, forgetting it, and the latest snapshot on the wire.

use goat2_engine_api::{ConsumeResetCreditOutcome, ConsumeResetCreditRequest};
use sha2::{Digest, Sha256};

use super::*;

/// The reset redemptions that got no answer yet, in the data folder.
const OPEN_RESETS_FILE: &str = "open-reset-redemptions.json";

/// One redemption as it was first sent. It is saved before that, so a host that stops halfway repeats it too.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenReset {
    instance_id: String,
    /// A hash of the provider's account id alone: the account key changes with the account's email.
    account: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credit_id: Option<String>,
    idempotency_key: String,
}

impl OpenReset {
    fn same_account(&self, other: &Self) -> bool {
        self.instance_id == other.instance_id && self.account == other.account
    }
}

impl Providers {
    /// An engine's rate limits ([goat2_engine_api::EngineEvent::ProviderUsage]) for the session's
    /// instance, kept as the latest for that instance and account. A snapshot naming another
    /// instance than the session's is dropped (a driver can only speak for its own account).
    pub fn record_usage(
        &self,
        host: &dyn ProvidersHost,
        session_instance: Option<&goat2_contracts::ids::ProviderInstanceId>,
        session_epoch: u64,
        producer: UsageProducer,
        mut usage: goat2_contracts::ProviderUsageSnapshot,
    ) {
        // Stale is the host's to say (C5-17): a driver cannot make a live session's usage look
        // ended. Recorded as absent, logged once.
        usage.status_detail = sanitize_usage_status_detail(usage.status_detail);
        if usage.status == Some(goat2_contracts::ProviderUsageStatus::Stale) {
            static LOGGED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!("a driver sent rate limits marked stale; recorded as current");
            }
            usage.status = None;
            usage.status_detail = None;
        }
        if session_instance != Some(&usage.provider_instance_id) {
            tracing::debug!("rate limits for another provider instance than the session's dropped");
            return;
        }
        let key = (
            usage.provider_instance_id.to_string(),
            usage.account_id.clone(),
        );
        {
            let mut state = self.state.lock().expect("providers");
            let current = state
                .usage_epochs
                .get(usage.provider_instance_id.as_str())
                .copied()
                .unwrap_or(0);
            if session_epoch != current {
                tracing::debug!(
                    "rate limits from a session older than the instance's account dropped"
                );
                return;
            }
            state.usage_seq += 1;
            let seq = state.usage_seq;
            note_reading(&mut state, &usage, ReadBy::Session);
            state.usage.insert(key, (seq, producer, usage));
        }
        self.publish(host);
    }

    /// Record a probe-produced usage snapshot (for example MiniMax Code quota from an ACP registry
    /// probe, or Claude/Antigravity/Grok via `probe_instance_full`). Uses the `epoch` captured
    /// before the probe started, verifies the instance is still present and enabled, and applies
    /// GOAT v1 `resolveUsageLimitsAfterProbe` (`packages/provider-core/src/server/usageLimits.ts:94-110`):
    /// - A transient `Unavailable` probe never overwrites a previously good snapshot in the same epoch.
    /// - A probe whose `checked_at` is strictly older than an existing non-unavailable snapshot in the
    ///   same epoch never overwrites the fresher snapshot.
    pub fn record_probe_usage(
        &self,
        host: &dyn ProvidersHost,
        epoch: u64,
        mut usage: goat2_contracts::ProviderUsageSnapshot,
    ) {
        use goat2_contracts::ProviderUsageStatus;
        usage.status_detail = sanitize_usage_status_detail(usage.status_detail);
        if usage.status == Some(ProviderUsageStatus::Stale) {
            static LOGGED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!("a driver sent rate limits marked stale; recorded as current");
            }
            usage.status = None;
            usage.status_detail = None;
        }
        let instance_id = usage.provider_instance_id.clone();
        let incoming_unavailable = usage.status == Some(ProviderUsageStatus::Unavailable);
        let key = (instance_id.to_string(), usage.account_id.clone());
        let recorded = {
            let mut state = self.state.lock().expect("providers");
            let active = state
                .instances
                .iter()
                .any(|i| i.instance_id == instance_id.as_str() && i.enabled);
            if !active {
                tracing::debug!(
                    instance = %instance_id,
                    "probe usage for deleted or disabled provider instance dropped"
                );
                return;
            }
            let current = state
                .usage_epochs
                .get(instance_id.as_str())
                .copied()
                .unwrap_or(0);
            if epoch != current {
                tracing::debug!(
                    "rate limits from a probe older than the instance's account dropped"
                );
                return;
            }
            let existing = state
                .usage
                .iter()
                .filter(|((inst, _), _)| inst == instance_id.as_str())
                .map(|(_, entry)| entry)
                .max_by_key(|(seq, _, _)| *seq)
                .map(|(_, _, snap)| snap);
            if let Some(existing) = existing
                && existing.status != Some(ProviderUsageStatus::Unavailable)
            {
                if incoming_unavailable {
                    tracing::debug!(
                        instance = %instance_id,
                        "transient unavailable probe kept existing good usage snapshot"
                    );
                    return;
                }
                if let (Ok(existing_at), Ok(incoming_at)) = (
                    chrono::DateTime::parse_from_rfc3339(&existing.checked_at),
                    chrono::DateTime::parse_from_rfc3339(&usage.checked_at),
                ) && existing_at > incoming_at
                {
                    tracing::debug!(
                        instance = %instance_id,
                        "older probe usage kept fresher existing usage snapshot"
                    );
                    return;
                }
            }
            state.usage_seq += 1;
            let seq = state.usage_seq;
            note_reading(&mut state, &usage, ReadBy::Check);
            state
                .usage
                .insert(key, (seq, UsageProducer::new("__probe__".into(), 0), usage));
            true
        };
        if recorded {
            self.publish(host);
        }
    }

    /// A session routed away from the provider's own service
    /// ([goat2_engine_api::EngineEvent::ProviderUsageRouted]): its reading is what the instance
    /// shows while the session lives, over account limits other sessions report, since those do
    /// not gate it. Mixed routing (one project through OpenCodex, another on OpenAI): the account
    /// limits show again once no routed session of the instance lives. Same instance and epoch
    /// checks as [Self::record_usage].
    pub fn record_routed_usage(
        &self,
        host: &dyn ProvidersHost,
        session_instance: Option<&goat2_contracts::ids::ProviderInstanceId>,
        session_epoch: u64,
        producer: UsageProducer,
        mut usage: goat2_contracts::ProviderUsageSnapshot,
    ) {
        usage.status_detail = sanitize_usage_status_detail(usage.status_detail);
        usage.account_id = None;
        if usage.windows.is_empty() {
            usage.status = Some(goat2_contracts::ProviderUsageStatus::Unavailable);
        } else if usage.status == Some(goat2_contracts::ProviderUsageStatus::Stale) {
            usage.status = None;
            usage.status_detail = None;
        }
        if session_instance != Some(&usage.provider_instance_id) {
            tracing::debug!(
                "routed usage for another provider instance than the session's dropped"
            );
            return;
        }
        {
            let mut state = self.state.lock().expect("providers");
            let current = state
                .usage_epochs
                .get(usage.provider_instance_id.as_str())
                .copied()
                .unwrap_or(0);
            if session_epoch != current {
                tracing::debug!(
                    "routed usage from a session older than the instance's account dropped"
                );
                return;
            }
            let held = state
                .routed_usage
                .entry(usage.provider_instance_id.to_string())
                .or_default();
            held.retain(|(by, _)| by != &producer);
            held.push((producer, usage));
        }
        self.publish(host);
    }

    /// Clear usage recorded for `instance_id` (for example when a MiniMax Code probe reports
    /// `QuotaReading::SignedOut`), honoring the pre-probe `epoch` and active instance check.
    pub fn clear_probe_usage(&self, host: &dyn ProvidersHost, instance_id: &str, epoch: u64) {
        let removed = {
            let mut state = self.state.lock().expect("providers");
            let active = state
                .instances
                .iter()
                .any(|i| i.instance_id == instance_id && i.enabled);
            let current = state.usage_epochs.get(instance_id).copied().unwrap_or(0);
            if !active || current != epoch {
                return;
            }
            let before = state.usage.len();
            forget_usage(&mut state, instance_id);
            state.usage.len() != before
        };
        if removed {
            self.publish(host);
        }
    }

    /// The session that reported rate limits ended ([Self::record_usage]'s producer): what it
    /// reported last, and nobody reported after it, is shown as stale (C5-17). A newer report
    /// from another session replaces it; a settings or auth change drops it.
    pub fn usage_session_ended(&self, host: &dyn ProvidersHost, producer: &UsageProducer) {
        let changed = {
            let mut state = self.state.lock().expect("providers");
            let mut changed = false;
            for held in state.routed_usage.values_mut() {
                let before = held.len();
                held.retain(|(by, _)| by != producer);
                changed |= held.len() != before;
            }
            state.routed_usage.retain(|_, held| !held.is_empty());
            for (_, by, usage) in state.usage.values_mut() {
                if by == producer
                    && usage.status != Some(goat2_contracts::ProviderUsageStatus::Stale)
                {
                    usage.status = Some(goat2_contracts::ProviderUsageStatus::Stale);
                    usage.status_detail = None;
                    changed = true;
                }
            }
            changed
        };
        if changed {
            self.publish(host);
        }
    }

    /// Redeem one earned reset of the plan limits of account_key, the account the person confirmed on. The reset
    /// may be used although this fails: the limits are then read again, and the next try on that account repeats the
    /// attempt as it was, with its key and its reset, until the provider answers it.
    pub async fn consume_reset_credit(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        account_key: &str,
        credit_id: Option<String>,
        idempotency_key: String,
    ) -> Result<ConsumeResetCreditOutcome, ProviderRefusal> {
        self.check_listed(instance_id)?;
        // No sign-in or sign-out of GOAT changes the account until the driver is done.
        let gate = self.auth_gate(instance_id);
        let _same_account = gate.lock().await;
        let instance = self.instance(instance_id).ok_or_else(|| {
            ProviderRefusal::NotFound(format!("No provider instance {instance_id}."))
        })?;
        if !instance.enabled {
            return Err(ProviderRefusal::NotAvailable(
                "Provider is disabled.".into(),
            ));
        }
        let factory = self.factory_of(&instance).ok_or_else(|| {
            ProviderRefusal::DriverUnavailable("Provider driver unavailable.".into())
        })?;
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        let account_id = {
            let state = self.state.lock().expect("providers");
            let usage = state
                .probes
                .get(instance_id)
                .and_then(|probe| wire_usage_in(&state, instance_id, &instance.driver, probe));
            let now = usage.and_then(|usage| usage.account_key);
            reported_account_id(&state, instance_id)
                .filter(|_| now.as_deref() == Some(account_key))
                .map(str::to_owned)
        };
        let account_id = account_id.ok_or_else(|| {
            ProviderRefusal::NotAllowed(
                "This provider is signed in to another account now. Check it again before you use a reset.".into(),
            )
        })?;
        let (attempt, repeated) = self.open_reset(OpenReset {
            instance_id: instance_id.to_owned(),
            account: format!("{:x}", Sha256::digest(&account_id)),
            credit_id,
            idempotency_key,
        })?;
        let request = ConsumeResetCreditRequest {
            credit_id: attempt.credit_id.clone(),
            idempotency_key: attempt.idempotency_key.clone(),
            expected_account_id: Some(account_id),
        };
        let answer = factory.consume_reset_credit(&target, request).await;
        use ConsumeResetCreditOutcome::{NoCredit, NothingToReset};
        let (settled, check) = match &answer {
            Ok(NothingToReset | NoCredit) => (true, false),
            Ok(_) => (true, true),
            // This try used nothing, which says nothing about an earlier one of the same attempt.
            Err(EngineError::Unsupported(_) | EngineError::NotAllowed(_)) => (!repeated, false),
            Err(_) => (false, true),
        };
        if settled {
            self.close_reset(&attempt);
        }
        if check {
            let checker = host.clone_host();
            let id = instance_id.to_owned();
            let task = tokio::spawn(async move {
                let _ = checker.providers().refresh(&*checker, Some(&id)).await;
            });
            host.track(&task);
        }
        answer.map_err(|error| match error {
            EngineError::NotAllowed(why) => ProviderRefusal::NotAllowed(why),
            EngineError::Unsupported(_) => ProviderRefusal::NotAvailable(
                "This provider can't use a limit reset from GOAT. Update it and try again.".into(),
            ),
            other => ProviderRefusal::Internal(other.to_string()),
        })
    }

    /// The attempt to send, and whether it is an earlier one of this account that never got its answer. Without
    /// the file nobody could tell a repeat from a second reset, so nothing is sent then.
    fn open_reset(&self, new: OpenReset) -> Result<(OpenReset, bool), ProviderRefusal> {
        let _file = self.open_resets.lock().expect("open resets");
        let unsaved = |error: std::io::Error| {
            tracing::warn!(%error, file = OPEN_RESETS_FILE, "reset redemption not started");
            ProviderRefusal::Internal(format!(
                "GOAT could not save this attempt in {OPEN_RESETS_FILE}. No reset was used."
            ))
        };
        let mut open = self.read_open_resets().map_err(unsaved)?;
        if let Some(earlier) = open.iter().find(|earlier| earlier.same_account(&new)) {
            return Ok((earlier.clone(), true));
        }
        open.push(new.clone());
        settings::save_private(&self.data_dir.join(OPEN_RESETS_FILE), &open).map_err(unsaved)?;
        Ok((new, false))
    }

    fn close_reset(&self, answered: &OpenReset) {
        let _file = self.open_resets.lock().expect("open resets");
        let saved = self.read_open_resets().and_then(|mut open| {
            open.retain(|other| !other.same_account(answered));
            settings::save_private(&self.data_dir.join(OPEN_RESETS_FILE), &open)
        });
        if let Err(error) = saved {
            // The next try repeats this attempt, which the provider answers as already redeemed.
            tracing::warn!(%error, file = OPEN_RESETS_FILE, "answered reset redemption still saved as open");
        }
    }

    fn read_open_resets(&self) -> std::io::Result<Vec<OpenReset>> {
        match std::fs::read(self.data_dir.join(OPEN_RESETS_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// The instance's usage epoch now: a session takes it before reading its settings.
    pub fn usage_epoch(&self, instance_id: &str) -> u64 {
        self.state
            .lock()
            .expect("providers")
            .usage_epochs
            .get(instance_id)
            .copied()
            .unwrap_or(0)
    }

    /// The rate limits recorded last for this instance (any account), account id cleared: what
    /// the providers list shows.
    pub fn latest_usage(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::ProviderUsageSnapshot> {
        latest_usage_in(&self.state.lock().expect("providers"), instance_id)
    }
}

/// The engine session that reported rate limits: its thread and engine process generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageProducer {
    pub(super) thread: goat2_contracts::ThreadId,
    pub(super) process_generation: u64,
}

impl UsageProducer {
    pub fn new(thread: goat2_contracts::ThreadId, process_generation: u64) -> Self {
        Self {
            thread,
            process_generation,
        }
    }
}

/// Drop every rate-limit snapshot of this instance (all accounts).
pub(super) fn forget_usage(state: &mut State, instance_id: &str) {
    state
        .usage
        .retain(|(instance, _), _| instance != instance_id);
    state.routed_usage.remove(instance_id);
    state.usage_scopes.remove(instance_id);
    *state
        .usage_epochs
        .entry(instance_id.to_owned())
        .or_default() += 1;
    state.health.clear_cooldowns_on_login(instance_id);
}

/// Who took a reading of an account's limits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadBy {
    /// Asked of the provider just now.
    Check,
    /// Sent by a running session.
    Session,
}

/// A reading can show that a used-up quota is over before its stated reset ([account_health]). An idle Codex
/// session can send the limits it last saw again, with a new time, so for Codex only a check shows it.
fn note_reading(state: &mut State, usage: &goat2_contracts::ProviderUsageSnapshot, by: ReadBy) {
    if let Some(driver) = account_select::driver_of(state, usage.provider_instance_id.as_str()) {
        if by == ReadBy::Session && driver == "codex" {
            return;
        }
        let now = goat2_engine_api::now_ms();
        state.health.note_reading(&driver, usage, now);
    }
}

/// The account id the provider sent last with this instance's limits.
pub(super) fn reported_account_id<'a>(state: &'a State, instance_id: &str) -> Option<&'a str> {
    state
        .usage
        .iter()
        .filter(|((instance, _), _)| instance == instance_id)
        .filter_map(|((_, account), (seq, _, _))| Some((*seq, account.as_deref()?.trim())))
        .filter(|(_, account)| !account.is_empty())
        .max_by_key(|(seq, _)| *seq)
        .map(|(_, account)| account)
}

pub(super) fn sanitize_usage_status_detail(detail: Option<String>) -> Option<String> {
    let redacted = detail.map(|d| goat2_secret_redaction::redact_diagnostic(&d));
    goat2_contracts::usage::sanitize_usage_status_detail(redacted)
}

/// The rate limits recorded last for this instance (any account), account id cleared; while a
/// routed session lives, its reading instead ([Providers::record_routed_usage]).
pub(super) fn latest_usage_in(
    state: &State,
    instance_id: &str,
) -> Option<goat2_contracts::ProviderUsageSnapshot> {
    if let Some((_, routed)) = state
        .routed_usage
        .get(instance_id)
        .and_then(|held| held.last())
    {
        return Some(routed.clone());
    }
    state
        .usage
        .iter()
        .filter(|((instance, _), _)| instance == instance_id)
        .map(|(_, entry)| entry)
        .max_by_key(|(seq, _, _)| *seq)
        .map(|(_, _, usage)| goat2_contracts::ProviderUsageSnapshot {
            account_id: None,
            ..usage.clone()
        })
}

/// The providers-list usage of an instance: the latest limits, account id cleared, with the
/// account key and masked label of lane goat2_p6_fleet_usage's identity rule
/// ([usage_account::identity]).
pub(super) fn wire_usage_in(
    state: &State,
    instance_id: &str,
    driver: &str,
    probe: &goat2_contracts::ProviderProbeResult,
) -> Option<goat2_contracts::ProviderWireUsage> {
    let mut wire: goat2_contracts::ProviderWireUsage = latest_usage_in(state, instance_id)?.into();
    // Every account id the driver reported with this instance's limits, with its arrival order.
    let reported = state
        .usage
        .iter()
        .filter(|((instance, _), _)| instance == instance_id)
        .map(|((_, account), (seq, _, _))| (*seq, account.as_deref()));
    let workspace = usage_account::workspace(state.usage_scopes.get(instance_id), probe);
    if let Some(id) = usage_account::identity(reported, driver, probe, workspace) {
        wire.account_key = Some(id.key);
        wire.account_label = Some(id.label);
    }
    wire.route = Some(usage_account::route(probe));
    Some(wire)
}

#[cfg(test)]
mod multi_account_usage_tests {
    use super::*;
    use goat2_contracts::{
        ProviderInstanceId, ProviderProbeResult, ProviderUsageSnapshot, ProviderUsageWindow,
        ServerProviderAuth, ServerProviderAuthStatus, ServerProviderState, UsageWindowKind,
    };

    fn probe_with_email(email: &str) -> ProviderProbeResult {
        let mut auth = ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated);
        auth.email = Some(email.to_owned());
        ProviderProbeResult {
            installed: true,
            status: ServerProviderState::Ready,
            auth,
            provider_sources: None,
            models: Vec::new(),
            slash_commands: None,
            skills: None,
            version: None,
            installed_version: None,
            cli: None,
            binary_path: None,
            checked_at: "2026-12-13T12:00:00Z".into(),
            message: None,
            catalog_freshness: None,
            catalog_fetched_at: None,
        }
    }

    fn snap(instance_id: &str, used_percent: f64) -> ProviderUsageSnapshot {
        ProviderUsageSnapshot {
            provider_instance_id: ProviderInstanceId::new(instance_id),
            account_id: None,
            checked_at: "2026-12-13T12:00:00Z".into(),
            windows: vec![ProviderUsageWindow {
                id: "gemini-weekly".into(),
                label: "Gemini Models · Weekly".into(),
                kind: UsageWindowKind::Weekly,
                model_ids: None,
                used_percent,
                resets_at: None,
                window_duration_mins: Some(7 * 24 * 60),
                exhausted: None,
                observed_at: None,
            }],
            status: None,
            status_detail: None,
            credits: None,
            reset_credits: None,
        }
    }

    #[test]
    fn wire_usage_and_forget_usage_stay_isolated_per_provider_instance() {
        let dir = tempfile::tempdir().unwrap();
        let providers = Providers::open(dir.path(), std::collections::BTreeMap::new());
        let mut state = providers.state.lock().unwrap();
        let producer = UsageProducer::new("__probe__".into(), 0);
        state.usage.insert(
            ("antigravity".into(), None),
            (1, producer.clone(), snap("antigravity", 24.0)),
        );
        state.usage.insert(
            ("antigravity-work".into(), None),
            (2, producer, snap("antigravity-work", 6.0)),
        );

        let primary_probe = probe_with_email("primary@example.com");
        let work_probe = probe_with_email("work@example.com");

        let primary_wire =
            wire_usage_in(&state, "antigravity", "antigravity", &primary_probe).unwrap();
        let work_wire =
            wire_usage_in(&state, "antigravity-work", "antigravity", &work_probe).unwrap();
        assert_eq!(primary_wire.provider_instance_id.as_str(), "antigravity");
        assert_eq!(primary_wire.windows[0].used_percent, 24.0);
        assert_eq!(work_wire.provider_instance_id.as_str(), "antigravity-work");
        assert_eq!(work_wire.windows[0].used_percent, 6.0);
        assert_ne!(primary_wire.account_key, work_wire.account_key);

        // Forgetting the secondary instance must never drop or fall back to the primary instance.
        forget_usage(&mut state, "antigravity-work");
        assert!(wire_usage_in(&state, "antigravity-work", "antigravity", &work_probe).is_none());
        let primary_after =
            wire_usage_in(&state, "antigravity", "antigravity", &primary_probe).unwrap();
        assert_eq!(primary_after.windows[0].used_percent, 24.0);
    }
}
