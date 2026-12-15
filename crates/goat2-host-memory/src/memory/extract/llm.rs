//! Stage 1 prefers a valid Memory pin, then warm session and ranked live models.
//! Only verified tool-disabled drivers may receive a digest. After two attempts,
//! or without a safe route (including Codex-only), extract locally.
//!
//! All LLM outputs are strictly verified in Rust before touching disk: speaker attribution
//! grounding (never misattributing assistant text or pasted assistant blocks as `src:user`),
//! chatter/numbered-list/dump rejection, secret/PII refusal, tombstone suppression, `<`/`>`
//! neutralization, 600-char cap, and canonical provenance/backlinks.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{ModelSelection, ServerProviderEntry, ServerProviderModel};
use goat2_engine_api::TextGenerationRequest;
use goat2_host_kit::lightweight_model::{self as light, AutoCandidate};
use goat2_memory::MemoryError;
use goat2_memory::paths::sanitize_slug;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::filters::{cap_bullets_to_budget, sanitize_touched_paths};
use super::shard::{append_entries_to_shard, load_tombstone_index, resolve_shard_target};
use super::{
    EPISODIC_ENTRY_MAX_CHARS, EpisodicProvenance, ExtractedEpisodicEntry, ExtractionOutcome,
    TurnDigest, extract_digest_now, generate_entry_id,
};
use crate::memory::boilerplate::TurnOriginKind;
use crate::memory::dream::{
    DreamFactoryLookup, DreamModelConsentConfig, DreamModelConsentStore, DreamModelPolicy,
    driver_supports_tool_disabled_text_generation, ready_for_memory, usable_memory_model,
};
#[cfg(test)]
use goat2_contracts::ServerProviderAuthStatus;

#[path = "llm_grounding.rs"]
mod grounding;
use self::grounding::{
    is_grounded_in_tokens, meaningful_tokens, prepare_stage1_prompt_input,
    sanitize_and_filter_llm_bullet,
};

/// Maximum session context tokens for Priority 1 session-model reuse (`100K` tokens).
pub const STAGE1_WARM_CACHE_MAX_TOKENS: u64 = 100_000;
/// Maximum prompt transcript characters sent to the Stage 1 extraction LLM.
const STAGE1_MAX_PROMPT_CHARS: usize = 12_000;
/// Hard per-route timeout for Stage 1 structured LLM extraction.
const STAGE1_LLM_TIMEOUT: Duration = Duration::from_secs(20);
/// Maximum concurrent Stage 1 LLM extractions in the background worker.
pub(super) const STAGE1_MAX_CONCURRENT_EXTRACTIONS: usize = 4;

/// Structured JSON output returned by the Stage 1 extraction LLM.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stage1LlmOutput {
    #[serde(default)]
    pub user_facts: Vec<String>,
    #[serde(default)]
    pub assistant_decisions: Vec<String>,
}

/// One resolved candidate route for Stage 1 LLM extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage1Route {
    pub tier: &'static str,
    pub instance_id: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
}

/// Strict JSON Schema for Stage 1 structured extraction output.
pub fn stage1_extraction_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "userFacts": {
                "type": "array",
                "items": { "type": "string" }
            },
            "assistantDecisions": {
                "type": "array",
                "items": { "type": "string" }
            }
        },
        "required": ["userFacts", "assistantDecisions"],
        "additionalProperties": false
    })
}

/// Host-wired or test-injected async Stage 1 LLM extractor.
#[async_trait]
pub trait EpisodicLlmExtractor: Send + Sync {
    async fn extract_turn(
        &self,
        memory_root: &Path,
        digest: &TurnDigest,
        prompt: &str,
        schema: &Value,
        cancel: &AtomicBool,
        cancel_notify: &Notify,
    ) -> Result<Option<(Stage1LlmOutput, String)>, String>;
}

/// Empty private temporary directory removed automatically on drop.
struct EmptyExtractScratchDir(PathBuf);

impl EmptyExtractScratchDir {
    fn create() -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!(
            "goat2-stage1-extract-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir(&path).map_err(|_| "stage1_scratch_dir_unavailable".to_owned())?;
        Ok(Self(path))
    }
}

impl Drop for EmptyExtractScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Rank a preview of the reported inventory. The bridge filters launch isolation
/// and rechecks the live row and authorization before each call.
pub fn resolve_stage1_extraction_routes(
    session_model: Option<&ModelSelection>,
    session_context_tokens: Option<u64>,
    providers: &[ServerProviderEntry],
    consent: &DreamModelConsentConfig,
    _configured_text_gen_instance: Option<&str>,
    startable: impl Fn(&str) -> bool,
    price_lookup: impl Fn(&str) -> (Option<f64>, Option<u64>),
) -> Vec<Stage1Route> {
    let mut routes: Vec<Stage1Route> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();

    let push_route = |routes: &mut Vec<Stage1Route>,
                      seen: &mut HashSet<(String, String)>,
                      tier: &'static str,
                      instance_id: String,
                      model: String| {
        if seen.insert((instance_id.clone(), model.clone())) {
            routes.push(Stage1Route {
                tier,
                instance_id,
                model,
                reasoning_effort: Some("low".to_owned()),
            });
        }
    };

    if consent.policy == DreamModelPolicy::DeterministicOnly {
        return routes;
    }
    if let DreamModelPolicy::Pinned {
        provider_instance_id,
        model_id,
    } = &consent.policy
        && consent.is_provider_authorized(provider_instance_id)
        && providers.iter().any(|p| {
            p.instance_id.as_str() == provider_instance_id
                && ready_for_memory(p)
                && is_model_usable(p, model_id)
        })
        && startable(provider_instance_id)
    {
        push_route(
            &mut routes,
            &mut seen,
            "llm_pinned",
            provider_instance_id.clone(),
            model_id.clone(),
        );
    }

    // Priority 1: Warm-cache / same-session model reuse when within <= 100K token bound.
    if let Some(sel) = session_model
        && session_context_tokens.unwrap_or(0) <= STAGE1_WARM_CACHE_MAX_TOKENS
    {
        let pid = sel.instance_id.as_str().trim();
        let model = sel.model.trim();
        if !pid.is_empty()
            && !model.is_empty()
            && startable(pid)
            && providers.iter().any(|p| {
                p.instance_id.as_str() == pid && ready_for_memory(p) && is_model_usable(p, model)
            })
        {
            push_route(
                &mut routes,
                &mut seen,
                "llm_session",
                pid.to_owned(),
                model.to_owned(),
            );
        }
    }

    // Priority 2a: Lightweight model on the turn's own provider instance (zero new cross-provider egress).
    if let Some(sel) = session_model {
        let pid = sel.instance_id.as_str().trim();
        if !pid.is_empty()
            && startable(pid)
            && let Some(entry) = providers
                .iter()
                .find(|p| p.instance_id.as_str() == pid && ready_for_memory(p))
            && let Some((inst, model)) =
                pick_lightweight_from_providers(std::slice::from_ref(entry), &seen, &price_lookup)
        {
            push_route(
                &mut routes,
                &mut seen,
                "llm_lightweight_same_provider",
                inst,
                model,
            );
        }
    }

    // Priority 2b: Shared lightweight fallback chain strictly across consented ready providers.
    // Never bypass cross-provider egress consent via default `text_generation_model_selection`.
    // Preserve the full route preview. Runtime uses at most two distinct pairs.
    let mut tried_instances: HashSet<String> =
        routes.iter().map(|r| r.instance_id.clone()).collect();
    for _ in 0..4 {
        let authorized_providers: Vec<ServerProviderEntry> = providers
            .iter()
            .filter(|p| {
                let pid = p.instance_id.as_str();
                !tried_instances.contains(pid)
                    && ready_for_memory(p)
                    && startable(pid)
                    && consent.is_provider_authorized(pid)
            })
            .cloned()
            .collect();
        let Some((inst, model)) =
            pick_lightweight_from_providers(&authorized_providers, &seen, &price_lookup)
        else {
            break;
        };
        tried_instances.insert(inst.clone());
        push_route(&mut routes, &mut seen, "llm_lightweight", inst, model);
    }

    // A single account can still recover from a retired model or per-model limit.
    if routes.len() == 1
        && let Some(primary) = providers
            .iter()
            .find(|p| p.instance_id.as_str() == routes[0].instance_id)
        && let Some((inst, model)) =
            pick_lightweight_from_providers(std::slice::from_ref(primary), &seen, &price_lookup)
    {
        push_route(
            &mut routes,
            &mut seen,
            "llm_lightweight_same_provider",
            inst,
            model,
        );
    }
    routes
}

fn is_model_usable(provider: &ServerProviderEntry, model_id: &str) -> bool {
    light::is_chat_model_id(model_id)
        && provider
            .probe
            .models
            .iter()
            .any(|m| m.slug == model_id && usable_memory_model(m))
}

fn is_auto_extract_model(model: &ServerProviderModel) -> bool {
    !model.is_custom && usable_memory_model(model) && light::is_chat_model_id(&model.slug)
}

fn pick_lightweight_from_providers(
    providers: &[ServerProviderEntry],
    skip: &HashSet<(String, String)>,
    price_lookup: &impl Fn(&str) -> (Option<f64>, Option<u64>),
) -> Option<(String, String)> {
    let mut pool: Vec<(&ServerProviderEntry, String, Vec<String>, Option<u64>)> = Vec::new();
    for entry in providers {
        if light::keeps_configured_model(&entry.driver) {
            continue;
        }
        for m in &entry.probe.models {
            if !is_auto_extract_model(m) {
                continue;
            }
            if skip.contains(&(entry.instance_id.as_str().to_owned(), m.slug.clone())) {
                continue;
            }
            let (price_usd, _) = price_lookup(&m.slug);
            let micros = price_usd
                .filter(|p| p.is_finite() && *p >= 0.0)
                .map(|p| (p * 1_000_000.0).round() as u64);
            pool.push((
                entry,
                m.slug.clone(),
                m.aliases.clone().unwrap_or_default(),
                micros,
            ));
        }
    }
    let ranked: Vec<AutoCandidate<'_>> = pool
        .iter()
        .enumerate()
        .map(|(pos, (entry, model_id, aliases, micros))| AutoCandidate {
            driver: &entry.driver,
            instance_id: entry.instance_id.as_str(),
            model_id: model_id.as_str(),
            aliases: aliases.as_slice(),
            lightweight: false,
            input_cost_micros_per_mtok: *micros,
            cost_rank: u32::try_from(pos).ok(),
        })
        .collect();
    let (at, _) = light::pick_auto(&ranked)?;
    let (entry, model_id, _, _) = pool.get(at)?;
    Some((entry.instance_id.as_str().to_owned(), model_id.clone()))
}

/// Bridges [`DreamFactoryLookup`] into [`EpisodicLlmExtractor`].
pub struct BridgedEpisodicLlmExtractor<L: DreamFactoryLookup> {
    lookup: Arc<L>,
    service: Option<std::sync::Weak<crate::memory::MemoryService>>,
}

impl<L: DreamFactoryLookup> BridgedEpisodicLlmExtractor<L> {
    pub fn new(lookup: Arc<L>) -> Self {
        Self {
            lookup,
            service: None,
        }
    }

    pub(crate) fn for_service(lookup: Arc<L>, service: &Arc<crate::memory::MemoryService>) -> Self {
        Self {
            lookup,
            service: Some(Arc::downgrade(service)),
        }
    }
}

#[async_trait]
impl<L: DreamFactoryLookup + 'static> EpisodicLlmExtractor for BridgedEpisodicLlmExtractor<L> {
    async fn extract_turn(
        &self,
        memory_root: &Path,
        digest: &TurnDigest,
        prompt: &str,
        schema: &Value,
        cancel: &AtomicBool,
        cancel_notify: &Notify,
    ) -> Result<Option<(Stage1LlmOutput, String)>, String> {
        if cancel.load(Ordering::SeqCst) {
            return Err("stage1_cancelled".to_owned());
        }
        let store = DreamModelConsentStore::new(memory_root.to_path_buf());
        let service = self.service.as_ref().and_then(std::sync::Weak::upgrade);
        let generation = service.as_ref().map(|s| s.policy_generation());
        let load = || {
            let mut consent = match &service {
                Some(svc) => svc.dream_engine().current_consent(),
                None => store.load(),
            }
            .map_err(|_| "stage1_policy_unavailable".to_owned())?;
            if let Some(svc) = &service {
                if !svc.is_enabled() || Some(svc.policy_generation()) != generation {
                    return Err("stage1_disabled".to_owned());
                }
                let policy = DreamModelPolicy::from_contract(&svc.dream_model_config());
                if policy != DreamModelPolicy::Auto
                    && consent.policy != DreamModelPolicy::DeterministicOnly
                {
                    consent.policy = policy;
                }
            } else if self.service.is_some() {
                return Err("stage1_disabled".to_owned());
            }
            Ok(consent)
        };
        let consent = load()?;
        if consent.policy == DreamModelPolicy::DeterministicOnly {
            return Ok(None);
        }
        self.lookup.refresh_for_memory().await;
        let consent = load()?;
        let eligible = |p: &ServerProviderEntry, cfg: &DreamModelConsentConfig| {
            ready_for_memory(p)
                && driver_supports_tool_disabled_text_generation(&p.driver)
                && cfg.policy != DreamModelPolicy::DeterministicOnly
                && cfg.is_provider_authorized(p.instance_id.as_str())
        };
        let providers: Vec<_> = self
            .lookup
            .list_provider_statuses()
            .into_iter()
            .filter(|p| eligible(p, &consent))
            .collect();
        let routes = resolve_stage1_extraction_routes(
            digest.session_model.as_ref(),
            digest.session_context_tokens,
            &providers,
            &consent,
            None,
            |pid| self.lookup.factory_for_start(pid).is_some(),
            |m| self.lookup.model_price_and_context(m),
        );
        if routes.is_empty() {
            return Ok(None);
        }

        let mut last_err = String::new();
        for route in routes.into_iter().take(2) {
            let current = load()?;
            if current.policy != consent.policy {
                return Ok(None);
            }
            let Some(provider) = self.lookup.list_provider_statuses().into_iter().find(|p| {
                p.instance_id.as_str() == route.instance_id
                    && eligible(p, &current)
                    && is_model_usable(p, &route.model)
            }) else {
                continue;
            };
            if cancel.load(Ordering::SeqCst) {
                return Err("stage1_cancelled".to_owned());
            }
            let Some((factory, target)) = self.lookup.factory_for_start(&route.instance_id) else {
                continue;
            };
            let scratch = EmptyExtractScratchDir::create()?;
            let req = TextGenerationRequest {
                thread_id: None,
                model: route.model.clone(),
                reasoning_effort: route.reasoning_effort.clone(),
                prompt: prompt.to_owned(),
                output_schema: schema.clone(),
                cwd: scratch.0.clone(),
                timeout: STAGE1_LLM_TIMEOUT,
            };
            // Claude verifies its exact CLI arguments at launch, including managed MCP.
            let generate = if provider.driver == "claudeAgent" {
                factory.generate_text_isolated(&target, req)
            } else {
                factory.generate_text(&target, req)
            };
            let answer_res = tokio::select! {
                biased;
                _ = cancel_notify.notified() => {
                    return Err("stage1_cancelled".to_owned());
                }
                res = tokio::time::timeout(STAGE1_LLM_TIMEOUT, generate) => res,
            };
            let current = load()?;
            if current.policy != consent.policy
                || !current.is_provider_authorized(&route.instance_id)
            {
                return Ok(None);
            }
            match answer_res {
                Ok(Ok(val)) => {
                    if !self.lookup.validate_schema(schema, &val) {
                        last_err = format!("stage1_schema_mismatch:{}", route.model);
                        continue;
                    }
                    match serde_json::from_value::<Stage1LlmOutput>(val) {
                        Ok(parsed)
                            if parsed
                                .user_facts
                                .iter()
                                .chain(&parsed.assistant_decisions)
                                .all(|v| v.trim().is_empty()) =>
                        {
                            last_err = "stage1_empty_output".to_owned();
                        }
                        Ok(parsed) => {
                            return Ok(Some((
                                parsed,
                                format!("{}:{}/{}", route.tier, route.instance_id, route.model),
                            )));
                        }
                        Err(_) => {
                            last_err = "stage1_parse_failed".to_owned();
                        }
                    }
                }
                Ok(Err(_)) => {
                    last_err = "stage1_generate_failed".to_owned();
                }
                Err(_) => {
                    last_err = format!("stage1_timeout:{}", route.model);
                }
            }
        }
        Err(if last_err.is_empty() {
            "stage1_no_route_succeeded".to_owned()
        } else {
            last_err
        })
    }
}

/// Shared runtime context for one Stage 1 structured LLM extraction invocation.
pub struct Stage1ExtractContext {
    pub memory_root: PathBuf,
    pub device_id: String,
    pub memory_enabled: bool,
    pub llm: Option<Arc<dyn EpisodicLlmExtractor>>,
    pub shard_write_lock: Arc<std::sync::Mutex<()>>,
    pub cancel: Arc<AtomicBool>,
    pub cancel_notify: Arc<Notify>,
}

/// Runs Stage 1 structured LLM extraction (Session Model -> Lightweight Chain -> Deterministic
/// Offline Fallback) and atomically appends verified episodic entries to the shard.
pub async fn extract_digest_with_llm_async(
    ctx: Stage1ExtractContext,
    digest: TurnDigest,
) -> Result<ExtractionOutcome, MemoryError> {
    let Stage1ExtractContext {
        memory_root,
        device_id,
        memory_enabled,
        llm,
        shard_write_lock,
        cancel,
        cancel_notify,
    } = ctx;
    if !memory_enabled {
        return Ok(ExtractionOutcome::skipped("memory_disabled"));
    }
    if digest.source_kind != TurnOriginKind::HumanDirect {
        return Ok(ExtractionOutcome::skipped("non_human_source"));
    }
    if digest.is_incognito {
        return Ok(ExtractionOutcome::skipped("incognito"));
    }
    let session_policy = crate::memory::access::SessionMemoryPolicy::from_ceiling(
        memory_enabled,
        digest.is_incognito,
        digest.access_ceiling,
    );
    if !session_policy.allows_extraction() {
        return Ok(ExtractionOutcome::skipped(
            "access_ceiling_below_read_write",
        ));
    }

    // Cheap local pre-filter before any LLM call.
    let Some(prepared) = prepare_stage1_prompt_input(&digest) else {
        // Still run deterministic fallback if explicit_decisions/messages contained secrets or
        // tombstoned text so `skipped_reason` remains accurate, with zero LLM calls.
        let root_c = memory_root.clone();
        let dev_c = device_id.clone();
        let dig_c = digest.clone();
        return tokio::task::spawn_blocking(move || {
            let _guard = shard_write_lock.lock().unwrap_or_else(|p| p.into_inner());
            extract_digest_now(&root_c, &dev_c, memory_enabled, &dig_c)
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))?;
    };

    if let Some(extractor) = llm {
        let schema = stage1_extraction_output_schema();
        match extractor
            .extract_turn(
                &memory_root,
                &digest,
                &prepared.prompt,
                &schema,
                &cancel,
                &cancel_notify,
            )
            .await
        {
            Ok(Some((llm_out, route_label))) => {
                tracing::debug!(
                    thread_id = %digest.thread_id,
                    route = %route_label,
                    user_facts = llm_out.user_facts.len(),
                    assistant_decisions = llm_out.assistant_decisions.len(),
                    "stage 1 LLM episodic extraction succeeded"
                );
                let user_lines = prepared.user_lines;
                let assistant_lines = prepared.assistant_lines;
                let root_c = memory_root.clone();
                let dev_c = device_id.clone();
                let dig_c = digest.clone();
                let lock_c = Arc::clone(&shard_write_lock);
                let outcome = tokio::task::spawn_blocking(move || {
                    let _guard = lock_c.lock().unwrap_or_else(|p| p.into_inner());
                    commit_verified_stage1_llm_output(
                        &root_c,
                        &dev_c,
                        &dig_c,
                        &user_lines,
                        &assistant_lines,
                        llm_out,
                    )
                })
                .await
                .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;
                if outcome.appended
                    || outcome.skipped_reason.as_deref() != Some("no_durable_signal")
                {
                    return Ok(outcome);
                }
                tracing::debug!(
                    thread_id = %digest.thread_id,
                    "stage 1 LLM userFacts did not ground (e.g. translated summary); falling back to deterministic extraction"
                );
            }
            Ok(None) => {
                tracing::debug!(
                    thread_id = %digest.thread_id,
                    "stage 1 LLM extraction unavailable; using deterministic offline fallback"
                );
            }
            Err(reason) if reason == "stage1_disabled" => {
                return Ok(ExtractionOutcome::skipped("memory_disabled"));
            }
            Err(reason) => {
                if cancel.load(Ordering::SeqCst) {
                    return Ok(ExtractionOutcome::skipped("cancelled"));
                }
                tracing::debug!(
                    thread_id = %digest.thread_id,
                    %reason,
                    "stage 1 LLM extraction failed; using deterministic offline fallback"
                );
            }
        }
    }

    if cancel.load(Ordering::SeqCst) {
        return Ok(ExtractionOutcome::skipped("cancelled"));
    }

    // Priority 3: Deterministic offline regex fallback.
    tokio::task::spawn_blocking(move || {
        let _guard = shard_write_lock.lock().unwrap_or_else(|p| p.into_inner());
        extract_digest_now(&memory_root, &device_id, memory_enabled, &digest)
    })
    .await
    .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))?
}

fn commit_verified_stage1_llm_output(
    memory_root: &Path,
    device_id: &str,
    digest: &TurnDigest,
    cleaned_user_lines: &[String],
    cleaned_assistant_lines: &[String],
    llm_out: Stage1LlmOutput,
) -> Result<ExtractionOutcome, MemoryError> {
    let observed_date = digest.observed_at.format("%Y-%m-%d").to_string();
    let observed_time = digest.observed_at.format("%H:%M UTC").to_string();
    let safe_device = sanitize_slug(device_id);
    let safe_thread = sanitize_slug(&digest.thread_id);
    let safe_project = digest
        .project_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(sanitize_slug);

    let (shard_path, scope) = resolve_shard_target(
        digest.bot_id.as_deref(),
        digest.exclude_shared_memory,
        &observed_date,
        &safe_device,
    );
    let tombstones = load_tombstone_index(memory_root)?;

    let user_token_set: HashSet<String> = cleaned_user_lines
        .iter()
        .flat_map(|l| meaningful_tokens(l))
        .collect();
    let assistant_token_set: HashSet<String> = cleaned_assistant_lines
        .iter()
        .flat_map(|l| meaningful_tokens(l))
        .collect();

    let mut seen_norm = HashSet::new();
    let mut blocked_by_secret = false;
    let mut blocked_by_tombstone = false;
    let mut raw_user_bullets = Vec::new();
    let mut raw_assistant_bullets = Vec::new();

    if !cleaned_user_lines.is_empty() {
        for cand in &llm_out.user_facts {
            let Some(clean) = sanitize_and_filter_llm_bullet(
                cand,
                &shard_path,
                &digest.thread_id,
                &tombstones,
                &mut seen_norm,
                &mut blocked_by_secret,
                &mut blocked_by_tombstone,
            ) else {
                continue;
            };
            // Deterministic speaker-attribution grounding guard:
            // Never attribute assistant-only text as a `src:user` fact.
            if is_grounded_in_tokens(&clean, &user_token_set) {
                raw_user_bullets.push(clean);
            } else if !cleaned_assistant_lines.is_empty()
                && is_grounded_in_tokens(&clean, &assistant_token_set)
            {
                raw_assistant_bullets.push(clean);
            }
        }
    }

    if !cleaned_assistant_lines.is_empty() {
        for cand in &llm_out.assistant_decisions {
            let Some(clean) = sanitize_and_filter_llm_bullet(
                cand,
                &shard_path,
                &digest.thread_id,
                &tombstones,
                &mut seen_norm,
                &mut blocked_by_secret,
                &mut blocked_by_tombstone,
            ) else {
                continue;
            };
            if is_grounded_in_tokens(&clean, &assistant_token_set)
                || is_grounded_in_tokens(&clean, &user_token_set)
            {
                raw_assistant_bullets.push(clean);
            }
        }
    }

    let user_bullets = cap_bullets_to_budget(raw_user_bullets, EPISODIC_ENTRY_MAX_CHARS);
    let assistant_bullets = cap_bullets_to_budget(raw_assistant_bullets, EPISODIC_ENTRY_MAX_CHARS);

    if user_bullets.is_empty() && assistant_bullets.is_empty() {
        let reason = if blocked_by_secret {
            "secret_or_pii_blocked"
        } else if blocked_by_tombstone {
            "tombstone_suppressed"
        } else {
            "no_durable_signal"
        };
        return Ok(ExtractionOutcome::skipped(reason));
    }

    let touched_paths = sanitize_touched_paths(&digest.touched_paths);
    let mut entries = Vec::new();
    if !user_bullets.is_empty() {
        entries.push(ExtractedEpisodicEntry {
            entry_id: generate_entry_id(digest.observed_at),
            provenance: EpisodicProvenance::User,
            observed_date: observed_date.clone(),
            scope: scope.clone(),
            bullets: user_bullets,
            touched_paths: touched_paths.clone(),
            shard_path: shard_path.clone(),
        });
    }
    if !assistant_bullets.is_empty() {
        entries.push(ExtractedEpisodicEntry {
            entry_id: generate_entry_id(digest.observed_at),
            provenance: EpisodicProvenance::Assistant,
            observed_date: observed_date.clone(),
            scope: scope.clone(),
            bullets: assistant_bullets,
            touched_paths: if entries.is_empty() {
                touched_paths
            } else {
                Vec::new()
            },
            shard_path: shard_path.clone(),
        });
    }

    let appended_markdown = append_entries_to_shard(
        memory_root,
        &shard_path,
        &observed_date,
        &observed_time,
        &safe_device,
        &safe_thread,
        safe_project.as_deref(),
        &entries,
    )?;

    Ok(ExtractionOutcome {
        appended: true,
        skipped_reason: None,
        entries,
        shard_path: Some(shard_path),
        appended_markdown: Some(appended_markdown),
    })
}

#[cfg(test)]
#[path = "llm_tests.rs"]
mod llm_tests;
