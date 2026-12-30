use super::super::*;
use super::{DreamModelDescriptor, DreamProviderCandidate};

/// Returns `true` strictly for host engine drivers whose `EngineFactory::generate_text`
/// implementation disables tools and MCP fail-closed inside an empty private directory:
/// - `claudeAgent`: `--tools ""`, `--disable-slash-commands`, `--strict-mcp-config`, tool attempts
///   rejected hard
/// - `pi` / `omo`: `disableTools: true`, `disableExtensions: true`, empty private temp dir
/// - `grok` / `antigravity` / `fx`: ephemeral ACP in empty private temp dir, empty MCP list,
///   permissions cancelled, filesystem/terminal/extension tool requests refused `-32601`
///
/// Drivers that run with built-in read tools enabled or fail-open MCP discovery (including
/// `codex` and any unlisted custom driver) remain strictly fail-closed (`false`). `mhc` is one: its
/// one-shot (`--no-tools --no-extensions --offline`) gives the model no tools, but its builtin MCP
/// extension still starts the user's `~/.omo/agent/mcp.json` servers.
pub fn driver_supports_tool_disabled_text_generation(driver: &str) -> bool {
    matches!(
        driver,
        "claudeAgent" | "pi" | "omo" | "grok" | "antigravity" | "fx"
    )
}

/// Returns `true` for GOAT 2 engine drivers whose `EngineFactory::start_strict_mcp_session`
/// enforces strict MCP-only sandboxing (zero built-in shell/fs/read/web/subagent tools, zero
/// user/global MCP servers, zero `launchArgs` escalation). Live runtime admission additionally
/// queries `EngineFactory::supports_strict_mcp_session()` directly on the active factory.
pub fn driver_supports_agentic_dream_sandbox(driver: &str) -> bool {
    matches!(driver, "codex" | "claudeAgent" | "antigravity")
}

/// A cached or bundled catalog is useful for display, never for automatic egress.
pub(crate) fn ready_for_memory(entry: &goat2_contracts::ServerProviderEntry) -> bool {
    use goat2_contracts::{CatalogFreshness, ServerProviderAuthStatus, ServerProviderState};
    entry.enabled
        && entry.probe.installed
        && entry.probe.status == ServerProviderState::Ready
        && entry.probe.auth.status == ServerProviderAuthStatus::Authenticated
        && matches!(
            entry.probe.catalog_freshness,
            None | Some(CatalogFreshness::Live)
        )
}

/// Claude's picker includes unreported manifest choices. Only a model confirmed
/// during initialization is a generation candidate for this account.
pub fn memory_inventory(
    rows: Option<Vec<goat2_contracts::ServerProviderEntry>>,
) -> Vec<goat2_contracts::ServerProviderEntry> {
    rows.unwrap_or_default()
        .into_iter()
        .filter_map(|mut row| {
            if row.driver == "claudeAgent" {
                row.probe
                    .models
                    .retain(|m| m.supports_text_generation == Some(true));
            }
            fresh_memory_probe(&row).then_some(row)
        })
        .collect()
}

/// True while an enabled, installed, non-unauthenticated Antigravity provider is still waiting
/// for its disposable live catalog check (`Warning` or `Ready` with `Cached` freshness, never
/// `Error` or `Disabled`, and not yet `fresh_memory_probe`).
fn provider_catalog_pending(r: &goat2_contracts::ServerProviderEntry) -> bool {
    r.driver == "antigravity"
        && r.enabled
        && r.probe.installed
        && r.probe.auth.status != goat2_contracts::ServerProviderAuthStatus::Unauthenticated
        && !fresh_memory_probe(r)
        && matches!(
            r.probe.status,
            goat2_contracts::ServerProviderState::Warning
                | goat2_contracts::ServerProviderState::Ready
        )
        && (r.probe.status == goat2_contracts::ServerProviderState::Warning
            || r.probe.catalog_freshness == Some(goat2_contracts::CatalogFreshness::Cached))
}

/// Wait for pending Antigravity catalogs even if another provider has fresh results.
pub async fn await_memory_inventory(
    rx: watch::Receiver<Option<Vec<goat2_contracts::ServerProviderEntry>>>,
) {
    await_memory_inventory_for(rx, None).await;
}

/// Wait up to 20s for the pinned provider to become fresh or stop pending, regardless of other
/// providers. Auto waits for all pending catalogs but caps the remaining wait at 5s once any
/// provider is fresh.
pub async fn await_memory_inventory_for(
    mut rx: watch::Receiver<Option<Vec<goat2_contracts::ServerProviderEntry>>>,
    pinned_instance_id: Option<&str>,
) {
    let pinned = pinned_instance_id.map(str::trim).filter(|s| !s.is_empty());
    let settled = |snapshot: &Option<Vec<goat2_contracts::ServerProviderEntry>>| {
        let rows = snapshot.as_deref().unwrap_or_default();
        if let Some(pid) = pinned {
            rows.iter()
                .any(|r| r.instance_id.as_str() == pid && fresh_memory_probe(r))
                || !rows
                    .iter()
                    .any(|r| r.instance_id.as_str() == pid && provider_catalog_pending(r))
        } else {
            !rows.iter().any(provider_catalog_pending)
        }
    };
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut auto_capped = false;
    loop {
        {
            let snapshot = rx.borrow_and_update();
            if settled(&snapshot) {
                return;
            }
            if pinned.is_none()
                && !auto_capped
                && snapshot
                    .as_deref()
                    .is_some_and(|rows| rows.iter().any(fresh_memory_probe))
            {
                auto_capped = true;
                deadline = deadline.min(tokio::time::Instant::now() + Duration::from_secs(5));
            }
        }
        match tokio::time::timeout_at(deadline, rx.changed()).await {
            Ok(Ok(())) => continue,
            Ok(Err(_)) => return,
            Err(_) => {
                tracing::warn!(
                    pinned_provider = ?pinned,
                    "Provider catalog still unavailable for Memory"
                );
                return;
            }
        }
    }
}

pub fn memory_probes_current(rows: &[goat2_contracts::ServerProviderEntry]) -> bool {
    memory_probes_current_for(rows, None)
}

/// Checks whether the current provider snapshot is fresh enough to skip a memory probe refresh.
/// Returns `false` if any enabled Antigravity catalog is still settling (`Warning`/`Cached`), or
/// if `pinned_instance_id` is enabled/installed/non-unauthenticated and not yet `fresh_memory_probe`.
pub fn memory_probes_current_for(
    rows: &[goat2_contracts::ServerProviderEntry],
    pinned_instance_id: Option<&str>,
) -> bool {
    if let Some(pid) = pinned_instance_id.map(str::trim).filter(|s| !s.is_empty())
        && let Some(row) = rows.iter().find(|r| r.instance_id.as_str() == pid)
        && row.enabled
        && row.probe.installed
        && row.probe.auth.status != goat2_contracts::ServerProviderAuthStatus::Unauthenticated
    {
        return fresh_memory_probe(row);
    }
    rows.iter().any(fresh_memory_probe)
        && !rows.iter().any(provider_catalog_pending)
        && rows
            .iter()
            .filter(|p| {
                p.enabled
                    && p.probe.installed
                    && p.probe.status == goat2_contracts::ServerProviderState::Ready
            })
            .all(fresh_memory_probe)
}

/// The host stamps successful inventory fetches. A busy refresh may return the old rows.
pub fn fresh_memory_probe(entry: &goat2_contracts::ServerProviderEntry) -> bool {
    let now = Utc::now();
    let recent = |stamp: &str| {
        DateTime::parse_from_rfc3339(stamp).is_ok_and(|at| {
            let age = now.signed_duration_since(at);
            age >= chrono::Duration::zero() && age < chrono::Duration::minutes(15)
        })
    };
    recent(&entry.probe.checked_at)
        && entry
            .probe
            .catalog_fetched_at
            .as_deref()
            .is_some_and(recent)
        && ready_for_memory(entry)
        && entry.probe.models.iter().any(|m| {
            usable_memory_model(m)
                && is_chat_model_id(&m.slug)
                && (entry.driver != "claudeAgent" || m.supports_text_generation == Some(true))
        })
}

pub(crate) fn usable_memory_model(m: &goat2_contracts::ServerProviderModel) -> bool {
    !m.slug.trim().is_empty()
        && !m.is_legacy.unwrap_or(false)
        && m.supports_text_generation != Some(false)
}

/// Maps live host [`goat2_contracts::ServerProviderEntry`] probes into [`DreamProviderCandidate`]
/// rows. Excludes legacy models and models with `supports_text_generation == Some(false)`, and sets
/// `supports_tool_disabled_isolation = true` strictly for drivers verified to run isolated
/// tool-disabled one-shot `EngineFactory::generate_text` with at least one eligible model.
pub fn dream_candidates_from_provider_entries(
    entries: &[goat2_contracts::ServerProviderEntry],
) -> Vec<DreamProviderCandidate> {
    dream_candidates_with_metadata(entries, |_| (None, None))
}

/// [`dream_candidates_from_provider_entries`] with per-model metadata for the Tier 1 `Auto`
/// ranking: `metadata(slug)` returns the known input price in USD per million tokens and the known
/// context window in tokens (`None` where unknown).
pub fn dream_candidates_with_metadata(
    entries: &[goat2_contracts::ServerProviderEntry],
    metadata: impl Fn(&str) -> (Option<f64>, Option<u64>),
) -> Vec<DreamProviderCandidate> {
    entries
        .iter()
        .map(|entry| {
            let ready = ready_for_memory(entry);
            let authenticated = entry.enabled
                && entry.probe.installed
                && entry.probe.auth.status
                    == goat2_contracts::ServerProviderAuthStatus::Authenticated;
            let models: Vec<DreamModelDescriptor> = entry
                .probe
                .models
                .iter()
                .filter(|m| usable_memory_model(m))
                .map(|m| {
                    let (input_usd_per_mtok, context_window_tokens) = metadata(&m.slug);
                    DreamModelDescriptor {
                        id: m.slug.clone(),
                        is_lightweight: is_lightweight_model_id(&m.slug),
                        cost_rank: None,
                        context_window_tokens,
                        input_cost_micros_per_mtok: input_cost_micros(input_usd_per_mtok),
                    }
                })
                .collect();
            let isolated =
                driver_supports_tool_disabled_text_generation(&entry.driver) && !models.is_empty();
            let agentic_sandbox =
                driver_supports_agentic_dream_sandbox(&entry.driver) && !models.is_empty();
            DreamProviderCandidate {
                provider_instance_id: entry.instance_id.as_str().to_owned(),
                driver_kind: entry.driver.clone(),
                authenticated,
                ready,
                supports_tool_disabled_isolation: isolated,
                supports_agentic_sandbox: agentic_sandbox,
                models,
            }
        })
        .collect()
}
