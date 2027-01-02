//! Per-host, per-provider `autoSwitchAccount` opt-out policy and unknown-candidate usage probing
//! before switching accounts (Spec L4-P2-04).
//!
//! Respects both the host-level `HostSettings.automatic_account_switching` setting and per-provider
//! `autoSwitchAccount = "false"` opt-outs stored on provider instances across interactive chats,
//! background workers, and scheduled tasks.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use goat2_contracts::{
    HostSettings, ProviderProbeResult, ProviderUsageSnapshot, ProviderUsageStatus,
    ServerProviderAuthStatus,
};
use goat2_engine_api::now_ms;

use super::account_moves::{Failover, default_account};
use super::account_select::same_provider;
use super::settings::{AUTO_SWITCH_ACCOUNT, auto_switch_account_of};
use super::*;

/// Maximum age of a usage reading before a candidate account's quota is considered unknown and
/// must be probed before automatically switching into it.
pub const CANDIDATE_USAGE_FRESHNESS_MS: i64 = 5 * 60 * 1000;

/// Bounded wait when probing unknown candidate accounts prior to automatic account switching so
/// a hung provider probe never stalls failover indefinitely.
pub const CANDIDATE_PROBE_TIMEOUT: Duration = Duration::from_secs(12);

/// Wire marker emitted in `ServerProviderEntry.config` when a provider instance explicitly opted
/// out of automatic account switching (`autoSwitchAccount = "false"`). Absent at defaults.
pub const AUTO_SWITCH_ACCOUNT_OFF_MARKER: &str = "autoSwitchAccountOff";

/// Execution surface asking whether automatic account switching is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoSwitchScope {
    InteractiveChat,
    BackgroundWorker,
    ScheduledTask,
}

/// Decision produced by evaluating host-level and per-provider `autoSwitchAccount` policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoSwitchPolicyVerdict {
    Allowed,
    DisabledByHost,
    DisabledByProvider { driver: String, instance_id: String },
}

impl AutoSwitchPolicyVerdict {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allowed)
    }
}

/// Pure policy check combining host-wide `automatic_account_switching` with per-provider
/// `autoSwitchAccount` opt-out (`"false"`).
///
/// Opt-out applies when:
/// - `HostSettings.automatic_account_switching` is `false`, OR
/// - `active_instance_id` (if given) has `autoSwitchAccount = "false"`, OR
/// - the provider's default/built-in instance (or any enabled instance of the same provider when
///   checking provider-wide policy) has `autoSwitchAccount = "false"`.
pub fn evaluate_auto_switch_policy(
    settings: &HostSettings,
    instances: &[ProviderInstance],
    driver: &str,
    acp_agent_id: Option<&str>,
    active_instance_id: Option<&str>,
    _scope: AutoSwitchScope,
) -> AutoSwitchPolicyVerdict {
    if !settings.automatic_account_switching {
        return AutoSwitchPolicyVerdict::DisabledByHost;
    }

    let matches_provider = |instance: &ProviderInstance| {
        instance.driver == driver
            && (driver != ACP_REGISTRY
                || (instance.acp_agent_id.is_some()
                    && instance.acp_agent_id.as_deref() == acp_agent_id))
    };

    if let Some(active_id) = active_instance_id
        && let Some(active) = instances
            .iter()
            .find(|i| i.instance_id == active_id && matches_provider(i))
        && auto_switch_account_of(&active.config) == Some(false)
    {
        return AutoSwitchPolicyVerdict::DisabledByProvider {
            driver: driver.to_owned(),
            instance_id: active.instance_id.clone(),
        };
    }

    let chosen_default = default_account(settings, driver);
    for instance in instances.iter().filter(|i| matches_provider(i)) {
        let is_provider_anchor =
            instance.instance_id == chosen_default || instance.instance_id == driver;
        if (is_provider_anchor || instance.enabled)
            && auto_switch_account_of(&instance.config) == Some(false)
        {
            return AutoSwitchPolicyVerdict::DisabledByProvider {
                driver: driver.to_owned(),
                instance_id: instance.instance_id.clone(),
            };
        }
    }

    AutoSwitchPolicyVerdict::Allowed
}

/// Whether `driver` reports live usage windows that can be probed before switching into a candidate.
pub fn driver_reports_usage_windows(driver: &str) -> bool {
    matches!(driver, "codex" | "claudeAgent" | "antigravity" | "grok")
}

/// Whether a candidate account's usage is unknown (unprobed, missing, stale, unavailable, or
/// older than [`CANDIDATE_USAGE_FRESHNESS_MS`]) and should be probed before switching into it.
pub fn candidate_needs_usage_probe(
    driver: &str,
    probe: Option<&ProviderProbeResult>,
    usage: Option<&ProviderUsageSnapshot>,
    now: i64,
) -> bool {
    let Some(probe) = probe else {
        return true;
    };
    if !probe.installed
        || matches!(
            probe.status,
            ServerProviderState::Error | ServerProviderState::Disabled
        )
        || probe.auth.status == ServerProviderAuthStatus::Unauthenticated
    {
        return false;
    }
    if !driver_reports_usage_windows(driver) {
        return false;
    }
    if probe
        .auth
        .auth_type
        .as_deref()
        .is_some_and(|t| t.eq_ignore_ascii_case("apikey") || t.eq_ignore_ascii_case("api_key"))
    {
        return false;
    }
    let probe_fresh = goat2_engine_api::parse_rfc3339_ms(&probe.checked_at)
        .is_some_and(|at| now.saturating_sub(at) <= CANDIDATE_USAGE_FRESHNESS_MS);
    let Some(usage) = usage else {
        // A probe that already finished recently without usage data (e.g. custom endpoint,
        // non-usage plan, or test fake) is settled and must not re-probe or block failover.
        return !probe_fresh;
    };
    if matches!(
        usage.status,
        Some(ProviderUsageStatus::Stale | ProviderUsageStatus::Unavailable)
    ) {
        return !probe_fresh;
    }
    if usage.windows.is_empty() {
        return !probe_fresh;
    }
    match goat2_engine_api::parse_rfc3339_ms(&usage.checked_at) {
        Some(checked_at) => {
            now.saturating_sub(checked_at) > CANDIDATE_USAGE_FRESHNESS_MS && !probe_fresh
        }
        None => !probe_fresh,
    }
}

/// Whether `config` explicitly opted out of automatic account switching.
pub fn is_config_opted_out(config: &BTreeMap<String, String>) -> bool {
    config
        .get(AUTO_SWITCH_ACCOUNT)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("false"))
}

impl Providers {
    /// Evaluates whether automatic account switching is allowed on this host for `driver` /
    /// `active_instance_id` under `scope` (interactive chat, background worker, or scheduled task).
    pub fn auto_switch_policy_for(
        &self,
        driver: &str,
        acp_agent_id: Option<&str>,
        active_instance_id: Option<&str>,
        scope: AutoSwitchScope,
    ) -> AutoSwitchPolicyVerdict {
        let settings = self.listing_settings();
        let state = self.locked();
        evaluate_auto_switch_policy(
            &settings,
            &state.instances,
            driver,
            acp_agent_id,
            active_instance_id,
            scope,
        )
    }

    /// Convenience boolean for whether automatic account switching is permitted for an instance.
    pub fn auto_switch_allowed_for_instance(
        &self,
        instance_id: &str,
        scope: AutoSwitchScope,
    ) -> bool {
        let Some(instance) = self.instance(instance_id) else {
            return self.listing_settings().automatic_account_switching;
        };
        self.auto_switch_policy_for(
            &instance.driver,
            instance.acp_agent_id.as_deref(),
            Some(instance_id),
            scope,
        )
        .is_allowed()
    }

    /// Returns candidate sibling accounts for `current` whose usage is currently unknown and
    /// should be probed before automatically switching into them.
    pub fn unknown_usage_failover_candidates(
        &self,
        current: &str,
        model: Option<&str>,
        at_limit: &BTreeSet<String>,
    ) -> Vec<String> {
        let Some(own) = self.instance(current) else {
            return Vec::new();
        };
        if !self
            .auto_switch_policy_for(
                &own.driver,
                own.acp_agent_id.as_deref(),
                Some(current),
                AutoSwitchScope::InteractiveChat,
            )
            .is_allowed()
        {
            return Vec::new();
        }
        let settings = self.listing_settings();
        let model = model.filter(|m| *m != "default");
        let among = |i: &ProviderInstance| same_provider(i, &own);
        let mut candidates = self.account_candidates(&settings, &among, model);
        if settings.exclude_api_keys_from_auto_switch {
            self.leave_out_paid(&among, &mut candidates, None);
            candidates.retain(|c| !c.api_key);
        }
        candidates.retain(|c| c.instance_id != current && !at_limit.contains(&c.instance_id));

        let now = now_ms();
        let state = self.locked();
        let order = settings
            .provider_account_order
            .get(&own.driver)
            .map_or(&[][..], Vec::as_slice);
        let ranked: Vec<&str> = std::iter::once(default_account(&settings, &own.driver))
            .chain(order.iter().map(String::as_str))
            .chain(candidates.iter().map(|c| c.instance_id.as_str()))
            .collect();
        let mut seen = BTreeSet::new();
        let mut unknown = Vec::new();
        for id in ranked {
            if !seen.insert(id) {
                continue;
            }
            let Some(candidate) = candidates.iter().find(|c| c.instance_id == id) else {
                continue;
            };
            if !super::account_health::takes_work(&candidate.health) || !candidate.offers_model {
                continue;
            }
            let probe = state.probes.get(id);
            let usage = super::usage::latest_usage_in(&state, id);
            if candidate_needs_usage_probe(&own.driver, probe, usage.as_ref(), now) {
                unknown.push(id.to_owned());
            }
        }
        unknown
    }

    /// Whether this provider explicitly opted out of `autoSwitchAccount` on this host (independent
    /// of the host-wide `automaticAccountSwitching` setting).
    pub fn is_provider_auto_switch_opted_out(
        &self,
        driver: &str,
        acp_agent_id: Option<&str>,
        active_instance_id: Option<&str>,
    ) -> bool {
        let state = self.locked();
        if let Some(id) = active_instance_id
            && let Some(inst) = state.instances.iter().find(|i| i.instance_id == id)
            && auto_switch_account_of(&inst.config) == Some(false)
        {
            return true;
        }
        state.instances.iter().any(|i| {
            i.driver == driver
                && (driver != ACP_REGISTRY || i.acp_agent_id.as_deref() == acp_agent_id)
                && auto_switch_account_of(&i.config) == Some(false)
        })
    }

    /// Probes unknown candidate accounts' usage before selecting a failover target, ensuring GOAT
    /// never switches blindly into an account whose quota is already exhausted or still unknown.
    ///
    /// Probes run in a tracked background task and are deduplicated per account so timing out the
    /// caller's bounded wait never cancels a running probe, never stalls `auto_refresh`, and never
    /// lets concurrent failovers invalidate each other's in-flight probes.
    pub async fn resolve_failover_with_usage_probe(
        &self,
        host: &dyn ProvidersHost,
        current: &str,
        model: Option<&str>,
        at_limit: &BTreeSet<String>,
        scope: AutoSwitchScope,
    ) -> Failover {
        let Some(own) = self.instance(current) else {
            return Failover::default();
        };
        if !self
            .auto_switch_policy_for(
                &own.driver,
                own.acp_agent_id.as_deref(),
                Some(current),
                scope,
            )
            .is_allowed()
        {
            return Failover::default();
        }

        let unknown = self.unknown_usage_failover_candidates(current, model, at_limit);
        let mut tracked: Vec<(String, u64)> = Vec::new();
        if !unknown.is_empty() {
            let mut to_start: Vec<(ProviderInstance, u64)> = Vec::new();
            {
                let mut state = self.locked();
                for id in &unknown {
                    let gen_now = state.gens.get(id).copied().unwrap_or(0);
                    let row_gen = state.row_gens.get(id).copied().unwrap_or(0);
                    // Reuse any probe already in flight for this candidate instead of bumping
                    // `gens` and invalidating a sibling failover's probe.
                    if gen_now > row_gen {
                        tracked.push((id.clone(), gen_now));
                        continue;
                    }
                    let Some(instance) = state
                        .instances
                        .iter()
                        .find(|i| i.instance_id == *id && self.listed(i))
                        .cloned()
                    else {
                        continue;
                    };
                    let generation = state.gens.entry(instance.instance_id.clone()).or_default();
                    *generation += 1;
                    let target_gen = *generation;
                    tracked.push((id.clone(), target_gen));
                    to_start.push((instance, target_gen));
                }
            }
            if !to_start.is_empty() {
                let probing = host.clone_host();
                let task = tokio::spawn(async move {
                    probing
                        .providers()
                        .probe_targets(&*probing, to_start, None, ProbeOptions::default())
                        .await;
                });
                host.track(&task);
            }
            let deadline = tokio::time::Instant::now() + CANDIDATE_PROBE_TIMEOUT;
            while tokio::time::Instant::now() < deadline {
                let still_in_flight = self.unfinished_probe_ids(&tracked);
                if still_in_flight.is_empty() {
                    break;
                }
                // Stop waiting as soon as the preferred candidate has settled and can take over.
                let mut excluded = at_limit.clone();
                excluded.extend(still_in_flight.iter().cloned());
                if let Some(first_unknown) = unknown.first()
                    && !still_in_flight.contains(first_unknown)
                    && self
                        .failover_account(current, model, &excluded)
                        .account
                        .is_some()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }

        // Exclude ONLY candidates whose probe is still unfinished after the bounded wait.
        // Accounts whose probe finished cleanly without usage data (e.g. API keys, custom
        // endpoints) fall back to account_health as usual.
        let still_in_flight = self.unfinished_probe_ids(&tracked);
        if still_in_flight.is_empty() {
            self.failover_account(current, model, at_limit)
        } else {
            let mut excluded = at_limit.clone();
            excluded.extend(still_in_flight);
            self.failover_account(current, model, &excluded)
        }
    }

    fn unfinished_probe_ids(&self, tracked: &[(String, u64)]) -> BTreeSet<String> {
        if tracked.is_empty() {
            return BTreeSet::new();
        }
        let state = self.locked();
        tracked
            .iter()
            .filter(|(id, target_gen)| state.row_gens.get(id).copied().unwrap_or(0) < *target_gen)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Checks whether a candidate selection among `driver` accounts can switch away from a
    /// limited default account, respecting both global and per-provider opt-out.
    pub(super) fn effective_switching_for_driver(
        &self,
        settings: &HostSettings,
        driver: &str,
        acp_agent_id: Option<&str>,
        active_instance_id: Option<&str>,
    ) -> bool {
        let state = self.locked();
        evaluate_auto_switch_policy(
            settings,
            &state.instances,
            driver,
            acp_agent_id,
            active_instance_id,
            AutoSwitchScope::InteractiveChat,
        )
        .is_allowed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{
        ProviderInstanceId, ProviderUsageWindow, ServerProviderAuth, ServerProviderState,
        UsageWindowKind,
    };
    use goat2_host_kit::settings::SettingsStore;

    fn inst(id: &str, driver: &str, opt_out: Option<&str>) -> ProviderInstance {
        let mut i = ProviderInstance::default_slot(driver);
        i.instance_id = id.to_owned();
        if let Some(val) = opt_out {
            i.config
                .insert(AUTO_SWITCH_ACCOUNT.to_owned(), val.to_owned());
        }
        i
    }

    fn ready_probe_age(age_ms: i64) -> ProviderProbeResult {
        let mut auth = ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated);
        auth.email = Some("dev@example.com".into());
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
            checked_at: goat2_engine_api::rfc3339_ms(now_ms() - age_ms),
            message: None,
            catalog_freshness: None,
            catalog_fetched_at: None,
        }
    }

    fn usage_snap(
        instance_id: &str,
        used_percent: f64,
        age_ms: i64,
        status: Option<ProviderUsageStatus>,
    ) -> ProviderUsageSnapshot {
        ProviderUsageSnapshot {
            provider_instance_id: ProviderInstanceId::new(instance_id),
            account_id: None,
            checked_at: goat2_engine_api::rfc3339_ms(now_ms() - age_ms),
            windows: vec![ProviderUsageWindow {
                id: "5h".into(),
                label: "5-hour".into(),
                kind: UsageWindowKind::Session,
                model_ids: None,
                used_percent,
                resets_at: None,
                window_duration_mins: Some(300),
                exhausted: None,
                observed_at: None,
            }],
            status,
            status_detail: None,
            credits: None,
            reset_credits: None,
        }
    }

    #[test]
    fn per_provider_opt_out_is_respected_across_all_scopes_without_blocking_other_providers() {
        let settings = HostSettings::default();
        assert!(settings.automatic_account_switching);
        let instances = vec![
            inst("codex", "codex", Some("false")),
            inst("codex-work", "codex", None),
            inst("claudeAgent", "claudeAgent", None),
            inst("claude-work", "claudeAgent", None),
        ];

        for scope in [
            AutoSwitchScope::InteractiveChat,
            AutoSwitchScope::BackgroundWorker,
            AutoSwitchScope::ScheduledTask,
        ] {
            let codex = evaluate_auto_switch_policy(
                &settings,
                &instances,
                "codex",
                None,
                Some("codex"),
                scope,
            );
            assert_eq!(
                codex,
                AutoSwitchPolicyVerdict::DisabledByProvider {
                    driver: "codex".into(),
                    instance_id: "codex".into(),
                }
            );
            let claude = evaluate_auto_switch_policy(
                &settings,
                &instances,
                "claudeAgent",
                None,
                Some("claudeAgent"),
                scope,
            );
            assert_eq!(claude, AutoSwitchPolicyVerdict::Allowed);
        }
    }

    #[test]
    fn host_global_opt_out_overrides_provider_opt_in() {
        let settings = HostSettings {
            automatic_account_switching: false,
            ..HostSettings::default()
        };
        let instances = vec![inst("codex", "codex", Some("true"))];
        assert_eq!(
            evaluate_auto_switch_policy(
                &settings,
                &instances,
                "codex",
                None,
                Some("codex"),
                AutoSwitchScope::ScheduledTask,
            ),
            AutoSwitchPolicyVerdict::DisabledByHost
        );
    }

    #[test]
    fn candidate_needs_usage_probe_when_missing_stale_unavailable_or_expired() {
        let now = now_ms();
        let old_probe = ready_probe_age(CANDIDATE_USAGE_FRESHNESS_MS + 10_000);
        let fresh_probe = ready_probe_age(1_000);
        let mut api_key_probe = old_probe.clone();
        api_key_probe.auth.auth_type = Some("apiKey".into());
        assert!(candidate_needs_usage_probe("codex", None, None, now));
        assert!(candidate_needs_usage_probe(
            "codex",
            Some(&old_probe),
            None,
            now
        ));
        assert!(!candidate_needs_usage_probe(
            "codex",
            Some(&fresh_probe),
            None,
            now
        ));
        assert!(!candidate_needs_usage_probe(
            "codex",
            Some(&api_key_probe),
            None,
            now
        ));
        assert!(candidate_needs_usage_probe(
            "antigravity",
            Some(&old_probe),
            Some(&usage_snap(
                "antigravity-2",
                10.0,
                1_000,
                Some(ProviderUsageStatus::Stale)
            )),
            now
        ));
        assert!(candidate_needs_usage_probe(
            "claudeAgent",
            Some(&old_probe),
            Some(&usage_snap(
                "claude-2",
                10.0,
                1_000,
                Some(ProviderUsageStatus::Unavailable)
            )),
            now
        ));
        assert!(candidate_needs_usage_probe(
            "codex",
            Some(&old_probe),
            Some(&usage_snap(
                "codex-2",
                10.0,
                CANDIDATE_USAGE_FRESHNESS_MS + 1_000,
                None
            )),
            now
        ));
        assert!(!candidate_needs_usage_probe(
            "codex",
            Some(&old_probe),
            Some(&usage_snap("codex-2", 10.0, 10_000, None)),
            now
        ));
    }

    #[test]
    fn unknown_usage_candidates_respect_provider_opt_out_and_skip_fresh_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(SettingsStore::open(dir.path()));
        let providers = Providers::open(dir.path(), BTreeMap::new());
        providers.attach_settings_store(Arc::clone(&settings));
        {
            let mut state = providers.locked();
            state.instances = vec![
                inst("codex", "codex", None),
                inst("codex-fresh", "codex", None),
                inst("codex-unknown", "codex", None),
            ];
            state.probes.insert("codex".into(), ready_probe_age(1_000));
            state
                .probes
                .insert("codex-fresh".into(), ready_probe_age(1_000));
            state.probes.insert(
                "codex-unknown".into(),
                ready_probe_age(CANDIDATE_USAGE_FRESHNESS_MS + 10_000),
            );
            state.usage.insert(
                ("codex-fresh".into(), None),
                (
                    1,
                    UsageProducer::new("t".into(), 0),
                    usage_snap("codex-fresh", 20.0, 5_000, None),
                ),
            );
        }

        let unknown = providers.unknown_usage_failover_candidates("codex", None, &BTreeSet::new());
        assert_eq!(unknown, vec!["codex-unknown".to_owned()]);

        // Opting out codex suppresses candidate probing completely.
        {
            let mut state = providers.locked();
            state.instances[0]
                .config
                .insert(AUTO_SWITCH_ACCOUNT.to_owned(), "false".to_owned());
        }
        let opted_out =
            providers.unknown_usage_failover_candidates("codex", None, &BTreeSet::new());
        assert!(opted_out.is_empty());
    }
}
