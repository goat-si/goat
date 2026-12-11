//! 2-layer runtime capability probe, per-process-generation freeze, and metadata-only telemetry
//! for Universal Code Mode (`goat_run`, D-2026-12-01-R §9.5 #4 & #6).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{ProviderCodeMode, ThreadId};
use rmcp::model::InitializeRequestParams;
use serde_json::Value;
use tokio::sync::Notify;

use crate::api::McpGrant;

/// Default maximum wait for Layer 1 engine capability probe before applying `unknown -> Off`.
pub const DEFAULT_PROBE_WAIT: Duration = Duration::from_secs(2);

/// Static `(driver)` priority table for native Code Mode support (§9.1 & §9.5 #4).
///
/// - `Some(true)`: driver is known to provide native Code Mode (`opencode`, `opencode2`, `pi`) ->
///   static table wins and hides `goat_run` to avoid double-wrapping.
/// - `Some(false)`: driver is known to NOT provide native Code Mode today (`claudeAgent`,
///   `antigravity`, `grok`, `cursor`, `fx`) -> exposes `goat_run` unless Layer 1 or Layer 2
///   explicitly reports a future native Code Mode (`has_native == true`).
/// - `None`: dynamic / unknown driver (`codex` checks Layer 1 `config/read` with native default
///   `true`; `acpRegistry` and other unknown drivers wait up to 2s for Layer 1 then fall back to
///   `unknown -> Off`).
pub fn static_native_code_mode(driver: &str) -> Option<bool> {
    match driver {
        "opencode" | "opencode2" | "pi" => Some(true),
        "claudeAgent" | "antigravity" | "grok" | "cursor" | "fx" => Some(false),
        _ => None,
    }
}

#[derive(Debug)]
struct ProbeSlot {
    frozen: Option<bool>,
    /// Layer 1 (engine initialization): `(has_native_code_mode, source)`.
    engine_probe: Option<(bool, String)>,
    /// Layer 2 (MCP `initialize`): `(client_name, has_native_cap)`.
    /// NEVER used for permissions or authorization — feature toggle hint only.
    mcp_init: Option<(Option<String>, bool)>,
    notify: Arc<Notify>,
}

impl Default for ProbeSlot {
    fn default() -> Self {
        Self {
            frozen: None,
            engine_probe: None,
            mcp_init: None,
            notify: Arc::new(Notify::new()),
        }
    }
}

/// Thread- and process-generation-anchored store for 2-layer Code Mode capability probing.
///
/// Because `/mcp` uses `NeverSessionManager` (stateless HTTP), all probe state and frozen
/// `tools/list` decisions are keyed strictly by `(ThreadId, process_generation)` from `McpGrant`.
#[derive(Default)]
pub struct CodeModeProbeStore {
    slots: Mutex<HashMap<(ThreadId, u64), ProbeSlot>>,
}

impl CodeModeProbeStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record Layer 1 engine capability probe result (`EngineEvent::NativeCodeModeDetected`) and
    /// wake any `tools/list` call waiting on this `(thread_id, process_generation)`.
    pub fn record_engine_probe(
        &self,
        thread_id: &ThreadId,
        process_generation: u64,
        has_native: bool,
        source: String,
    ) {
        let notify = {
            let mut slots = self.slots.lock().expect("code_mode_probes");
            let slot = slots
                .entry((thread_id.clone(), process_generation))
                .or_default();
            slot.engine_probe = Some((has_native, source));
            slot.notify.clone()
        };
        notify.notify_waiters();
    }

    /// Record Layer 2 MCP `initialize` client capability hint.
    /// Never used for permissions or authorization — capability toggle hint only.
    pub fn record_mcp_initialize(
        &self,
        thread_id: &ThreadId,
        process_generation: u64,
        client_name: Option<&str>,
        has_native_cap: bool,
    ) {
        let mut slots = self.slots.lock().expect("code_mode_probes");
        let slot = slots
            .entry((thread_id.clone(), process_generation))
            .or_default();
        slot.mcp_init = Some((client_name.map(str::to_owned), has_native_cap));
    }

    /// Resolve whether `goat_run` (`code.run`) should be exposed for `grant`, freezing the decision
    /// per `(thread_id, process_generation)` so `tools/list` stays stable for prompt caching.
    pub async fn resolve_exposed(&self, grant: &McpGrant, wait_budget: Duration) -> bool {
        self.resolve_exposed_with_sandbox(grant, wait_budget, None)
            .await
    }

    /// Resolve whether `goat_run` (`code.run`) should be exposed for `grant`, gating off
    /// fail-closed whenever `sandbox_gate_reason` is `Some(...)`.
    pub async fn resolve_exposed_with_sandbox(
        &self,
        grant: &McpGrant,
        wait_budget: Duration,
        sandbox_gate_reason: Option<&str>,
    ) -> bool {
        // 0. OS sandbox probe failure or unverified Windows sandbox gates off fail-closed.
        if sandbox_gate_reason.is_some() {
            return false;
        }

        let key = (grant.thread_id.clone(), grant.process_generation);

        // 1. Frozen decision wins immediately (prompt cache stability).
        {
            let slots = self.slots.lock().expect("code_mode_probes");
            if let Some(slot) = slots.get(&key)
                && let Some(exposed) = slot.frozen
            {
                return exposed;
            }
        }

        // 2. Explicit `ProviderCodeMode::Off` always wins immediately.
        if grant.code_mode_setting == ProviderCodeMode::Off {
            return self.freeze(&key, false);
        }

        let driver = grant.driver_kind.as_deref();

        // 3. Static table always-native drivers (`opencode`, `pi`) win immediately (even if a
        //    probe conflicts, per §9.5 #4).
        if let Some(d) = driver
            && static_native_code_mode(d) == Some(true)
        {
            return self.freeze(&key, false);
        }

        // 4. Codex: if Layer 1 `config/read` explicitly reported `has_native == false`, expose
        //    `goat_run`; otherwise Codex's static default is native Code Mode (`true` -> hide).
        if driver == Some("codex") {
            let exposed = {
                let slots = self.slots.lock().expect("code_mode_probes");
                matches!(
                    slots.get(&key).and_then(|s| s.engine_probe.as_ref()),
                    Some((false, _))
                )
            };
            return self.freeze(&key, exposed);
        }

        // 5. Known non-native drivers (`claudeAgent`, `antigravity`, `grok`, `cursor`, `fx`):
        //    expose immediately unless Layer 1 or Layer 2 explicitly detected a future native
        //    Code Mode.
        if let Some(d) = driver
            && static_native_code_mode(d) == Some(false)
        {
            let has_native = {
                let slots = self.slots.lock().expect("code_mode_probes");
                slots.get(&key).is_some_and(|s| {
                    s.engine_probe.as_ref().is_some_and(|(native, _)| *native)
                        || s.mcp_init.as_ref().is_some_and(|(_, native)| *native)
                })
            };
            return self.freeze(&key, !has_native);
        }

        // 6. Dynamic / unknown drivers (`acpRegistry`, custom ACP, or unknown): wait up to
        //    `wait_budget` (2s) for Layer 1 engine probe; if still unknown -> `unknown -> Off`.
        let wait_notify = {
            let mut slots = self.slots.lock().expect("code_mode_probes");
            let slot = slots.entry(key.clone()).or_default();
            if let Some(frozen) = slot.frozen {
                return frozen;
            }
            if slot.engine_probe.is_some() {
                None
            } else {
                Some(slot.notify.clone())
            }
        };

        if let Some(notify) = wait_notify
            && !wait_budget.is_zero()
        {
            let notified = notify.notified();
            tokio::pin!(notified);
            // Register waiter before re-checking to prevent missed wakeups.
            notified.as_mut().enable();
            let already_arrived = {
                let slots = self.slots.lock().expect("code_mode_probes");
                slots
                    .get(&key)
                    .is_some_and(|s| s.frozen.is_some() || s.engine_probe.is_some())
            };
            if !already_arrived {
                let _ = tokio::time::timeout(wait_budget, notified).await;
            }
        }

        let (exposed, unknown_fallback) = {
            let slots = self.slots.lock().expect("code_mode_probes");
            let slot = slots.get(&key);
            if let Some(frozen) = slot.and_then(|s| s.frozen) {
                return frozen;
            }
            let l2_native = slot
                .and_then(|s| s.mcp_init.as_ref())
                .is_some_and(|(_, native)| *native);
            match slot.and_then(|s| s.engine_probe.as_ref()) {
                Some((true, _)) => (false, false),
                Some((false, _)) => (!l2_native, false),
                None => (false, true),
            }
        };

        if unknown_fallback {
            emit_code_mode_telemetry(&CodeModeTelemetry {
                driver_kind: driver.unwrap_or("unknown"),
                provider_version: None,
                code_mode_exposed: false,
                tool_name: "tools/list",
                status: "unknown_fallback_off",
                error_reason: Some("probe_timeout_unknown_off"),
                inner_calls: 0,
                parallel_max_inflight: 0,
                task_calls: 0,
                aborted_needs_human: false,
                completed_before_abort: 0,
                duration_ms: wait_budget.as_millis().min(u64::MAX as u128) as u64,
                args_bytes: 0,
                outbound_bytes: 0,
                truncated: false,
            });
        }

        self.freeze(&key, exposed)
    }

    fn freeze(&self, key: &(ThreadId, u64), exposed: bool) -> bool {
        let mut slots = self.slots.lock().expect("code_mode_probes");
        let slot = slots.entry(key.clone()).or_default();
        if let Some(existing) = slot.frozen {
            return existing;
        }
        slot.frozen = Some(exposed);
        exposed
    }

    /// Clear all probe slots for `thread_id` (called on process exit / token revoke / thread delete).
    pub fn clear_thread(&self, thread_id: &ThreadId) {
        let mut slots = self.slots.lock().expect("code_mode_probes");
        slots.retain(|(tid, _), _| tid != thread_id);
    }
}

/// Inspect MCP `initialize` params (Layer 2 hint only; never used for permissions) for native
/// Code Mode indicators.
pub fn detect_mcp_init_native_code_mode(req: &InitializeRequestParams) -> (Option<String>, bool) {
    let client_name =
        (!req.client_info.name.trim().is_empty()).then(|| req.client_info.name.trim().to_owned());

    let mut has_native = false;
    let check_value = |v: &Value| -> bool {
        match v {
            Value::Bool(b) => *b,
            Value::Object(map) => {
                map.get("enabled").and_then(Value::as_bool).unwrap_or(false)
                    || map
                        .get("supported")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
            }
            _ => false,
        }
    };

    const KEYS: &[&str] = &[
        "codeMode",
        "code_mode",
        "nativeCodeMode",
        "native_code_mode",
    ];
    if let Some(exp) = &req.capabilities.experimental {
        for key in KEYS {
            if let Some(map) = exp.get(*key) {
                let v = Value::Object(map.clone());
                if check_value(&v) || map.is_empty() {
                    has_native = true;
                }
            }
        }
    }
    for key in KEYS {
        if let Some(v) = req.capabilities.extra.get(*key)
            && check_value(v)
        {
            has_native = true;
        }
    }

    (client_name, has_native)
}

/// Coarse byte-size bucket for argument payloads (metadata-only telemetry; never logs content).
pub fn args_bytes_bucket(bytes: usize) -> &'static str {
    match bytes {
        0..=256 => "0-256",
        257..=1024 => "257-1024",
        1025..=4096 => "1025-4096",
        4097..=16384 => "4097-16384",
        _ => "16385+",
    }
}

/// Strictly metadata-only telemetry record for Code Mode (`D-2026-12-01-R` §9.5 #6).
/// Contains ZERO argument values, ZERO script text, and ZERO tool output values.
#[derive(Debug, Clone)]
pub struct CodeModeTelemetry<'a> {
    pub driver_kind: &'a str,
    pub provider_version: Option<&'a str>,
    pub code_mode_exposed: bool,
    pub tool_name: &'a str,
    pub status: &'a str,
    pub error_reason: Option<&'a str>,
    pub inner_calls: u32,
    pub parallel_max_inflight: u32,
    pub task_calls: u32,
    pub aborted_needs_human: bool,
    pub completed_before_abort: u32,
    pub duration_ms: u64,
    pub args_bytes: usize,
    pub outbound_bytes: usize,
    pub truncated: bool,
}

/// Emit one structured metadata-only tracing event under target `"goat2.code_mode"`.
pub fn emit_code_mode_telemetry(record: &CodeModeTelemetry<'_>) {
    let os = std::env::consts::OS;
    let sandbox = crate::screen::win_sandbox::sandbox_tag();
    let args_bytes_bucket = args_bytes_bucket(record.args_bytes);
    tracing::info!(
        target: "goat2.code_mode",
        driver_kind = record.driver_kind,
        provider_version = record.provider_version.unwrap_or("unknown"),
        os = os,
        sandbox = sandbox,
        code_mode_exposed = record.code_mode_exposed,
        tool_name = record.tool_name,
        status = record.status,
        error_reason = record.error_reason.unwrap_or(""),
        inner_calls = record.inner_calls,
        parallel_max_inflight = record.parallel_max_inflight,
        task_calls = record.task_calls,
        aborted_needs_human = record.aborted_needs_human,
        completed_before_abort = record.completed_before_abort,
        duration_ms = record.duration_ms,
        args_bytes_bucket = args_bytes_bucket,
        outbound_bytes = record.outbound_bytes,
        truncated = record.truncated,
        "code_mode_event"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(thread: &str, pgen: u64, driver: Option<&str>, setting: ProviderCodeMode) -> McpGrant {
        McpGrant {
            thread_id: ThreadId::new(thread),
            process_generation: pgen,
            host_generation: 1,
            model_id: None,
            screen_capable: true,
            driver_kind: driver.map(str::to_owned),
            provider_instance_id: driver.map(str::to_owned),
            code_mode_setting: setting,
            agent_tool_listing: goat2_contracts::AgentToolListing::Core,
            client: None,
        }
    }

    #[tokio::test]
    async fn static_drivers_and_explicit_off_resolve_without_waiting() {
        let store = CodeModeProbeStore::new();
        let long_wait = Duration::from_secs(10);

        // Claude / Antigravity / Grok / Cursor expose goat_run immediately under Auto.
        for drv in ["claudeAgent", "antigravity", "grok", "cursor"] {
            let g = grant(&format!("t_{drv}"), 1, Some(drv), ProviderCodeMode::Auto);
            assert!(
                store.resolve_exposed(&g, long_wait).await,
                "{drv} should expose goat_run"
            );
        }

        // OpenCode / Pi hide goat_run even if a probe claims false (static table wins).
        for drv in ["opencode", "pi"] {
            let tid = ThreadId::new(format!("t_{drv}"));
            store.record_engine_probe(&tid, 1, false, "test_conflict".into());
            let g = grant(tid.as_str(), 1, Some(drv), ProviderCodeMode::Auto);
            assert!(
                !store.resolve_exposed(&g, long_wait).await,
                "{drv} must hide goat_run (static table priority)"
            );
        }

        // Codex hides by default when no probe arrived, and hides when probe reports true.
        let codex_default = grant("t_codex_default", 1, Some("codex"), ProviderCodeMode::Auto);
        assert!(!store.resolve_exposed(&codex_default, long_wait).await);

        let codex_disabled_tid = ThreadId::new("t_codex_off");
        store.record_engine_probe(&codex_disabled_tid, 1, false, "codex_config_read".into());
        let codex_disabled = grant("t_codex_off", 1, Some("codex"), ProviderCodeMode::Auto);
        assert!(store.resolve_exposed(&codex_disabled, long_wait).await);

        // Explicit Off always hides immediately even on Claude.
        let claude_off = grant(
            "t_claude_off",
            1,
            Some("claudeAgent"),
            ProviderCodeMode::Off,
        );
        assert!(!store.resolve_exposed(&claude_off, long_wait).await);
    }

    #[tokio::test]
    async fn future_native_probe_hides_claude_and_freezes_per_process_generation() {
        let store = CodeModeProbeStore::new();
        let tid = ThreadId::new("t_freeze");

        // Generation 1: Auto on claudeAgent -> exposed and frozen.
        let g1 = grant("t_freeze", 1, Some("claudeAgent"), ProviderCodeMode::Auto);
        assert!(store.resolve_exposed(&g1, Duration::from_millis(50)).await);

        // Late probe in generation 1 MUST NOT flip frozen decision (prompt cache stability).
        store.record_engine_probe(&tid, 1, true, "late_probe".into());
        assert!(store.resolve_exposed(&g1, Duration::from_millis(50)).await);

        // Generation 2: fresh probe saying has_native = true -> hidden and frozen!
        store.record_engine_probe(&tid, 2, true, "future_claude_native".into());
        let g2 = grant("t_freeze", 2, Some("claudeAgent"), ProviderCodeMode::Auto);
        assert!(!store.resolve_exposed(&g2, Duration::from_millis(50)).await);
    }

    #[tokio::test]
    async fn acp_registry_waits_for_probe_and_falls_back_to_off_on_timeout() {
        let store = Arc::new(CodeModeProbeStore::new());

        // Case 1: probe never arrives -> unknown -> Off after wait_budget.
        let g_timeout = grant(
            "t_acp_timeout",
            1,
            Some("acpRegistry"),
            ProviderCodeMode::Auto,
        );
        assert!(
            !store
                .resolve_exposed(&g_timeout, Duration::from_millis(25))
                .await
        );

        // Case 2: probe arrives asynchronously with has_native = false -> exposed!
        let store_bg = store.clone();
        let tid = ThreadId::new("t_acp_ready");
        let tid_bg = tid.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(15)).await;
            store_bg.record_engine_probe(&tid_bg, 1, false, "acp_initialize_absent".into());
        });
        let g_ready = grant(tid.as_str(), 1, Some("acpRegistry"), ProviderCodeMode::Auto);
        assert!(
            store
                .resolve_exposed(&g_ready, Duration::from_secs(2))
                .await
        );

        // Case 3: ACP agent advertises `_meta.codeMode: true` -> hidden!
        let tid_native = ThreadId::new("t_acp_native");
        store.record_engine_probe(&tid_native, 1, true, "acp_initialize_meta".into());
        let g_native = grant(
            tid_native.as_str(),
            1,
            Some("acpRegistry"),
            ProviderCodeMode::Auto,
        );
        assert!(
            !store
                .resolve_exposed(&g_native, Duration::from_secs(2))
                .await
        );
    }

    /// A panic while the probe slots are locked must not turn every later probe into a panic.
    #[tokio::test]
    async fn a_poisoned_slot_lock_keeps_probes_answering() {
        let store = std::sync::Arc::new(CodeModeProbeStore::new());
        let holder = store.clone();
        let poisoned = std::thread::spawn(move || {
            let _guard = holder.slots.lock();
            panic!("poison the probe slots");
        })
        .join();
        assert!(poisoned.is_err());
        assert!(store.slots.is_poisoned());

        let g = grant("thr_poison", 1, Some("codex"), ProviderCodeMode::Auto);
        store
            .resolve_exposed(&g, Duration::from_millis(10))
            .await;
        store.clear_thread(&ThreadId::new("thr_poison"));
    }
}
