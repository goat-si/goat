//! `goat_describe` (`surface.describe`) discovery, TF-IDF ranking, Levenshtein suggestions,
//! caller availability, coverage metadata, and host-bound pagination cursors.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use crate::api::{self, SurfaceResult};

use super::{entry, invalid, registry, signature, version};

const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "do", "does", "for", "from", "get", "has",
    "have", "how", "i", "in", "into", "is", "it", "me", "my", "of", "on", "or", "our", "please",
    "show", "that", "the", "their", "them", "there", "these", "they", "this", "to", "use", "want",
    "what", "when", "where", "which", "with", "you", "your",
];

const ALLOWED_DESCRIBE_KEYS: &[&str] = &[
    "path",
    "name",
    "tool",
    "resource",
    "verb",
    "paths",
    "query",
    "detail",
    "limit",
    "cursor",
    "includeOutputSchema",
    "topic",
];

const MAX_QUERY_CHARS: usize = 500;
const MAX_QUERY_TOKENS: usize = 32;
const MAX_NEAREST_CHARS: usize = 200;

const NONE_NEXT_HINT: &str = "No path shares a word with this query, which does not mean GOAT lacks the capability. Try other words, a path from nearest, or goat_describe without arguments for every resource.";

/// Host switches that turn whole groups of paths on or off for every caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Switches {
    /// The Slack tool tiers this host's Slack connection turns on (none when it is not connected).
    pub slack: goat2_contracts::SlackToolGate,
    /// The Discord tools this host's Discord connections turn on (none when none is connected).
    pub discord: goat2_contracts::DiscordToolGate,
    /// The Telegram tools this host's Telegram connections turn on (none when none is connected).
    pub telegram: goat2_contracts::TelegramToolGate,
    /// Configured & enabled `media.*` models visible to MCP callers.
    pub media: super::media_gen::MediaToolGate,
    /// `bot.propose` / `bot.proposals`.
    pub proposals: bool,
    /// `artifact.{create,update,read,list,delete,promote}` (GOAT Artifacts P1-B; the store switch).
    pub artifacts: bool,
    /// `screen.run` (goat_screen_run): false when computer use, agent browser access and agent
    /// device access are all off on this host.
    pub screen_tools: bool,
}

impl Switches {
    #[cfg(test)]
    pub(crate) fn all_for_tests() -> Self {
        Self {
            slack: goat2_contracts::SlackToolGate {
                connected: true,
                members: true,
                history: true,
                search: true,
            },
            discord: goat2_contracts::DiscordToolGate { connected: true },
            telegram: goat2_contracts::TelegramToolGate { connected: true },
            media: super::media_gen::MediaToolGate::all_for_tests(),
            proposals: true,
            artifacts: true,
            screen_tools: true,
        }
    }

    /// Whether a channel tool is held back by its host gate.
    pub(crate) fn channel_hides(&self, path: &str) -> bool {
        self.slack.hides(path) || self.discord.hides(path) || self.telegram.hides(path)
    }

    /// Whether the host's screen switch holds `screen.run` back for every caller.
    pub(crate) fn screen_hides(&self, path: &str) -> bool {
        !self.screen_tools && path == "screen.run"
    }

    pub(crate) async fn resolve(
        host: &dyn crate::api::McpHost,
        caller: Option<&api::Caller>,
    ) -> Self {
        let media = resolve_media_gate_cached(host).await;
        Self::with_media(host, caller, media).await
    }

    /// The switches a `tools/list` answer needs. Resolving the media gate can probe the signed-in media CLIs for
    /// seconds while an agent waits for its tools, and only the Full listing shows `media.*` tools.
    pub(crate) async fn resolve_for_listing(
        host: &dyn crate::api::McpHost,
        caller: Option<&api::Caller>,
        listing: goat2_contracts::AgentToolListing,
    ) -> Self {
        if listing == goat2_contracts::AgentToolListing::Full {
            return Self::resolve(host, caller).await;
        }
        Self::with_media(host, caller, super::media_gen::MediaToolGate::empty()).await
    }

    async fn with_media(
        host: &dyn crate::api::McpHost,
        caller: Option<&api::Caller>,
        media: super::media_gen::MediaToolGate,
    ) -> Self {
        Self {
            slack: host.slack_tool_gate(caller),
            discord: host.discord_tool_gate(),
            telegram: host.telegram_tool_gate(),
            media,
            proposals: host.bot_proposals_enabled(),
            artifacts: host.artifacts_enabled(),
            screen_tools: host.screen_tools_enabled().await,
        }
    }
}

/// Short TTL for `Switches::resolve`'s per-`data_dir` media gate cache (`LiveProbeCache` already
/// absorbs slow CLI probes for 15s, so 3s avoids per-`goat_describe` vault/prefs/probe churn
/// while keeping CLI auth state fresh).
const MEDIA_GATE_CACHE_TTL: Duration = Duration::from_secs(3);
const MAX_MEDIA_GATE_CACHE_DIRS: usize = 16;

const MEDIA_ALLOWLISTED_ENV_VARS: [&str; 6] = [
    "OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "XAI_API_KEY",
    "VERTEX_AI_ACCESS_TOKEN",
    "VERTEX_AI_PROJECT",
    "VERTEX_AI_LOCATION",
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    ino: u64,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileStamp {
        len: meta.len(),
        modified: meta.modified().ok(),
        #[cfg(unix)]
        ino: std::os::unix::fs::MetadataExt::ino(&meta),
    })
}

fn collect_dir_stamps(
    dir: &Path,
    prefix: &str,
    depth: usize,
    exclude_name: Option<&str>,
    out: &mut Vec<(String, Option<FileStamp>)>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if exclude_name.is_some_and(|skip| skip == name) {
            continue;
        }
        let path = entry.path();
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if let Ok(ft) = entry.file_type()
            && ft.is_dir()
            && depth > 0
        {
            collect_dir_stamps(&path, &rel, depth - 1, None, out);
        } else {
            out.push((rel, file_stamp(&path)));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MediaGateFingerprint {
    env_present: [bool; 6],
    prefs: Option<FileStamp>,
    secrets: Vec<(String, Option<FileStamp>)>,
    auth: Vec<(String, Option<FileStamp>)>,
}

fn media_gate_fingerprint(data_dir: &Path) -> MediaGateFingerprint {
    let env_present = MEDIA_ALLOWLISTED_ENV_VARS.map(|name| {
        std::env::var(name)
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
    });
    let prefs = file_stamp(&data_dir.join("media-gen").join("provider-prefs.json"));
    let mut secrets = Vec::new();
    collect_dir_stamps(
        &data_dir.join("secrets"),
        "",
        0,
        Some("vault.lock"),
        &mut secrets,
    );
    secrets.sort_by(|a, b| a.0.cmp(&b.0));
    let mut auth = Vec::new();
    collect_dir_stamps(&data_dir.join("auth"), "", 2, None, &mut auth);
    auth.sort_by(|a, b| a.0.cmp(&b.0));
    MediaGateFingerprint {
        env_present,
        prefs,
        secrets,
        auth,
    }
}

struct CachedMediaGate {
    fingerprint: MediaGateFingerprint,
    fetched_at: Instant,
    gate: super::media_gen::MediaToolGate,
}

#[derive(Default)]
struct MediaGateSlot {
    gate_lock: tokio::sync::Mutex<()>,
    cached: Mutex<Option<CachedMediaGate>>,
}

static MEDIA_GATE_CACHE: LazyLock<Mutex<HashMap<PathBuf, Arc<MediaGateSlot>>>> =
    LazyLock::new(Mutex::default);

#[cfg(test)]
fn clear_media_gate_cache_for_dir(dir: &Path) {
    let key = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
    MEDIA_GATE_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&key);
}

fn media_gate_slot(key: &Path) -> Arc<MediaGateSlot> {
    let mut cache = MEDIA_GATE_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(slot) = cache.get(key) {
        return Arc::clone(slot);
    }
    if cache.len() >= MAX_MEDIA_GATE_CACHE_DIRS {
        cache.retain(|_, slot| {
            Arc::strong_count(slot) > 1
                || slot
                    .cached
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .is_some_and(|c| c.fetched_at.elapsed() < MEDIA_GATE_CACHE_TTL)
        });
        if cache.len() >= MAX_MEDIA_GATE_CACHE_DIRS {
            cache.clear();
        }
    }
    Arc::clone(cache.entry(key.to_owned()).or_default())
}

async fn resolve_media_gate_cached(
    host: &dyn crate::api::McpHost,
) -> super::media_gen::MediaToolGate {
    let (Some(assets), Some(data_dir)) = (host.asset_service(), host.data_dir()) else {
        return super::media_gen::MediaToolGate::empty();
    };
    let key = std::fs::canonicalize(&data_dir).unwrap_or_else(|_| data_dir.clone());
    let fp = media_gate_fingerprint(&key);
    let slot = media_gate_slot(&key);
    if let Some(hit) = slot
        .cached
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .filter(|c| c.fingerprint == fp && c.fetched_at.elapsed() < MEDIA_GATE_CACHE_TTL)
    {
        return hit.gate.clone();
    }
    let _guard = slot.gate_lock.lock().await;
    let fp = media_gate_fingerprint(&key);
    if let Some(hit) = slot
        .cached
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .filter(|c| c.fingerprint == fp && c.fetched_at.elapsed() < MEDIA_GATE_CACHE_TTL)
    {
        return hit.gate.clone();
    }
    let caps = goat2_host_media_gen::MediaGenService::new(assets, data_dir)
        .capabilities_live()
        .await;
    let gate = super::media_gen::MediaToolGate::from_capabilities(&caps);
    *slot
        .cached
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(CachedMediaGate {
        fingerprint: fp,
        fetched_at: Instant::now(),
        gate: gate.clone(),
    });
    gate
}

mod discovery;
pub(super) use discovery::listed_in_full;
use discovery::{
    EntryFields, RankedMatch, described, is_available_to_caller, is_exact_match, nearest,
    parse_query_tokens, visible_in_describe,
};

fn resolve_describe_path(obj: &serde_json::Map<String, Value>) -> Result<Option<String>, String> {
    let mut targets: Vec<String> = Vec::new();
    for key in ["path", "name", "tool"] {
        if let Some(v) = obj.get(key) {
            let Some(s) = v.as_str().filter(|s| !s.trim().is_empty()) else {
                return Err(format!("{key} must be a non-empty string"));
            };
            targets.push(s.to_owned());
        }
    }
    match (obj.get("resource"), obj.get("verb")) {
        (Some(r), Some(v)) => {
            let Some(rs) = r.as_str().filter(|s| !s.trim().is_empty()) else {
                return Err("resource and verb must be non-empty strings".into());
            };
            let Some(vs) = v.as_str().filter(|s| !s.trim().is_empty()) else {
                return Err("resource and verb must be non-empty strings".into());
            };
            targets.push(format!("{rs}.{vs}"));
        }
        (Some(r), None) => {
            let Some(rs) = r.as_str().filter(|s| !s.trim().is_empty()) else {
                return Err("resource must be a non-empty string".into());
            };
            targets.push(rs.to_owned());
        }
        (None, Some(_)) => {
            return Err("verb requires resource".into());
        }
        (None, None) => {}
    }
    let Some(first) = targets.first().cloned() else {
        return Ok(None);
    };
    let canonical = |s: &str| {
        entry(s)
            .and_then(|e| e["path"].as_str())
            .unwrap_or(s)
            .to_owned()
    };
    let first_canonical = canonical(&first);
    if targets.iter().any(|t| canonical(t) != first_canonical) {
        return Err("Conflicting path aliases".into());
    }
    Ok(Some(first))
}

/// A `screen.run` topic answer over the caller's tool-result cap (the 22 KB v1 `"all"` topic
/// on Antigravity's 8 KiB) is refused with the topics that fit, in place of a truncated preview
/// whose "smaller limit" hint cannot help a single document.
pub(super) fn refuse_screen_topic_over_cap(
    args: &Value,
    result: SurfaceResult,
    max_bytes: usize,
) -> SurfaceResult {
    let Some(topic) = args.get("topic").and_then(Value::as_str).map(str::trim) else {
        return result;
    };
    if !matches!(result, SurfaceResult::Ok { .. }) {
        return result;
    }
    let bytes = serde_json::to_string(&result).map_or(0, |s| s.len());
    if bytes <= max_bytes {
        return result;
    }
    let fitting: Vec<&str> = goat2_host_mcp_catalog::SCREEN_TARGET_API_TOPICS
        .iter()
        .copied()
        .filter(|t| *t != "all" && *t != topic)
        .collect();
    invalid(
        entry("surface.describe").expect("registry has surface.describe"),
        format!(
            "topic \"{topic}\" is {bytes} B, over this engine's {max_bytes} B tool-result cap; read topics {} one at a time.",
            fitting.join(", ")
        ),
    )
}

/// A `paths` answer over the caller's tool-result cap (`project.update` and `project.create` with
/// `includeOutputSchema` on Antigravity's 8 KiB) keeps the entries that fit, whole and in request
/// order, and names the rest in `deferred`, in place of a truncated preview that drops every entry
/// and whose "smaller limit" hint `paths` cannot follow. Unchanged when it fits or no entry fits.
pub(super) fn fit_described_paths_to_cap(result: SurfaceResult, max_bytes: usize) -> SurfaceResult {
    let fits = |r: &SurfaceResult| serde_json::to_string(r).is_ok_and(|s| s.len() <= max_bytes);
    let entries = match &result {
        SurfaceResult::Ok { value, .. } if value["depth"] == "paths" && !fits(&result) => {
            value["entries"].as_array().cloned().unwrap_or_default()
        }
        _ => return result,
    };
    let with_kept = |kept: &[bool]| {
        let mut fitted = result.clone();
        if let SurfaceResult::Ok { value, .. } = &mut fitted {
            let (keep, defer): (Vec<_>, Vec<_>) =
                entries.iter().zip(kept).partition(|(_, keep)| **keep);
            value["entries"] = keep.into_iter().map(|(e, _)| e.clone()).collect();
            value["deferred"] = defer.into_iter().map(|(e, _)| e["path"].clone()).collect();
            value["next"] = json!(format!(
                "Over this engine's {max_bytes} B tool-result cap: describe the deferred paths in another call."
            ));
        }
        fitted
    };
    // Every path starts deferred; keeping an entry only removes its path from `deferred`.
    let mut kept = vec![false; entries.len()];
    for i in 0..entries.len() {
        kept[i] = true;
        kept[i] = fits(&with_kept(&kept));
    }
    if kept.contains(&true) {
        with_kept(&kept)
    } else {
        result
    }
}

pub(super) fn describe_with_proposals(
    args: &Value,
    caller: &api::Caller,
    screen_capable: bool,
    code_mode_exposed: bool,
    switches: &Switches,
) -> SurfaceResult {
    let describe_entry = entry("surface.describe").expect("registry has surface.describe");
    let Some(obj) = args.as_object() else {
        return invalid(describe_entry, "Expected object arguments".into());
    };
    for key in obj.keys() {
        if !ALLOWED_DESCRIBE_KEYS.contains(&key.as_str()) {
            return invalid(
                describe_entry,
                format!("Unknown goat_describe argument: {key}"),
            );
        }
    }
    let detail = match args.get("detail") {
        None => "summary",
        Some(Value::String(s)) if matches!(s.as_str(), "names" | "summary" | "full") => s.as_str(),
        _ => {
            let message = "Invalid detail: use names, summary or full".into();
            return invalid(describe_entry, message);
        }
    };
    let include_output_schema = match args.get("includeOutputSchema") {
        None => false,
        Some(Value::Bool(b)) => *b,
        _ => {
            return invalid(
                describe_entry,
                "includeOutputSchema must be a boolean".into(),
            );
        }
    };
    let topic = match args.get("topic") {
        None => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim()),
        _ => {
            return invalid(describe_entry, "topic must be a non-empty string".into());
        }
    };
    let resolved_path = match resolve_describe_path(obj) {
        Ok(p) => p,
        Err(msg) => return invalid(describe_entry, msg),
    };
    if let Some(query_val) = args.get("query") {
        let Some(q) = query_val.as_str() else {
            return invalid(describe_entry, "query must be a string".into());
        };
        if q.chars().count() > MAX_QUERY_CHARS {
            return invalid(
                describe_entry,
                format!("query exceeds maximum length of {MAX_QUERY_CHARS} characters"),
            );
        }
    }
    if let Some(cursor_val) = args.get("cursor")
        && !cursor_val.is_string()
    {
        return invalid(describe_entry, "cursor must be a string".into());
    }
    if let Some(limit_val) = args.get("limit")
        && limit_val.as_u64().is_none_or(|n| !(1..=50).contains(&n))
    {
        return invalid(describe_entry, "limit must be 1 to 50".into());
    }

    let entries = registry();
    // GOAT 1 describe.ts:264: outside a GOAT thread, path and paths default to full detail.
    let path_detail = match args.get("detail") {
        None if crate::core::mcp_ops::outside_client_for_caller(caller).is_some() => "full",
        _ => detail,
    };

    if let Some(paths_val) = args.get("paths") {
        if args.get("query").is_some() || resolved_path.is_some() {
            return invalid(
                describe_entry,
                "paths cannot be combined with path or query".into(),
            );
        }
        let Some(paths) = paths_val.as_array() else {
            return invalid(
                describe_entry,
                "paths must be an array of 1 to 10 non-empty strings".into(),
            );
        };
        if paths.is_empty() || paths.len() > 10 {
            return invalid(
                describe_entry,
                "paths must contain between 1 and 10 items".into(),
            );
        }
        let mut found = Vec::new();
        let mut missing = Vec::new();
        for p in paths {
            let Some(s) = p.as_str().filter(|s| !s.trim().is_empty()) else {
                return invalid(
                    describe_entry,
                    "each item in paths must be a non-empty string".into(),
                );
            };
            if let Some(e) = entry(s)
                .filter(|e| visible_in_describe(e, screen_capable, code_mode_exposed, switches))
            {
                if let Some(t) = topic {
                    if e["path"] != "screen.run" {
                        return invalid(
                            describe_entry,
                            "topic is supported only for screen.run (core, tab, app, phone, errors, all)"
                                .into(),
                        );
                    }
                    if goat2_host_mcp_catalog::screen_target_api_topic(t).is_none() {
                        return invalid(
                            describe_entry,
                            format!(
                                "Unknown topic \"{t}\" for screen.run; use core, tab, app, phone, errors, or all"
                            ),
                        );
                    }
                }
                if !found
                    .iter()
                    .any(|existing: &Value| existing["path"] == e["path"])
                {
                    found.push(described(
                        e,
                        path_detail,
                        true,
                        caller,
                        switches,
                        include_output_schema,
                        topic,
                    ));
                }
            } else {
                missing.push(
                    json!({"path": s, "nearest": nearest(s, screen_capable, code_mode_exposed, switches)}),
                );
            }
        }
        return SurfaceResult::ok(json!({"depth": "paths", "entries": found, "missing": missing}));
    }

    if detail == "full" && (args.get("query").is_some() || resolved_path.is_none()) {
        return invalid(
            describe_entry,
            "detail \"full\" describes paths: pass one as path, such as \"thread.send\", or up to 10 as paths, without query.".into(),
        );
    }

    if topic.is_some() && (args.get("query").is_some() || resolved_path.is_none()) {
        return invalid(
            describe_entry,
            "topic requires path (such as \"screen.run\") or paths without query.".into(),
        );
    }

    if let Some(q) = args.get("query").and_then(Value::as_str) {
        // Redacted before splitting: token pieces would pass whole-token redaction (MCP-T3 S4).
        let redacted_query = crate::auth::redact_client_tokens(q);
        let q = redacted_query.as_str();
        let resource_filter = resolved_path.as_deref();
        if let Some(r) = resource_filter.filter(|r| !goat2_host_mcp_catalog::is_resource(r)) {
            return invalid(describe_entry, goat2_host_mcp_catalog::not_a_resource(r));
        }
        let q_trimmed = q.trim();
        let (words, ignored_words) = parse_query_tokens(q_trimmed);

        let mut hidden = Vec::new();
        let mut corpus = Vec::new();
        for e in entries {
            if let Some(resource) = resource_filter
                && e["path"]
                    .as_str()
                    .is_none_or(|p| p.split('.').next() != Some(resource))
            {
                continue;
            }
            let path_str = e["path"].as_str().unwrap_or("");
            if (!code_mode_exposed && path_str == "code.run")
                || switches.channel_hides(path_str)
                || switches.media.hides(path_str)
                || switches.screen_hides(path_str)
            {
                continue;
            }
            if !screen_capable && e["path"] == "screen.run" {
                if let Some(fields) = EntryFields::from_entry(e) {
                    hidden.push(fields);
                }
                continue;
            }
            if let Some(fields) = EntryFields::from_entry(e) {
                corpus.push(fields);
            }
        }
        let not_served = hidden
            .iter()
            .filter(|doc| {
                is_exact_match(doc.entry, q_trimmed)
                    || words.iter().any(|term| doc.weighted_tf(term) > 0.0)
            })
            .count();

        let searched_count = corpus.len();
        let idfs: Vec<f64> = words
            .iter()
            .map(|term| {
                let df = corpus
                    .iter()
                    .filter(|doc| doc.weighted_tf(term) > 0.0)
                    .count();
                ((searched_count as f64 + 1.0) / (df as f64 + 1.0)).ln() + 1.0
            })
            .collect();

        let mut ranked = Vec::new();
        for doc in &corpus {
            let exact = is_exact_match(doc.entry, q_trimmed);
            let mut matched_words = Vec::new();
            let mut unmatched_words = Vec::new();
            let mut score = 0.0f64;
            for (idx, term) in words.iter().enumerate() {
                let wtf = doc.weighted_tf(term);
                if wtf > 0.0 {
                    score += wtf * idfs[idx];
                    matched_words.push(term.clone());
                } else {
                    unmatched_words.push(term.clone());
                }
            }
            if exact || !matched_words.is_empty() {
                let tier = if exact {
                    0
                } else if !words.is_empty() && matched_words.len() == words.len() {
                    1
                } else {
                    2
                };
                ranked.push(RankedMatch {
                    tier,
                    score,
                    matched_count: matched_words.len(),
                    path: doc.path,
                    entry: doc.entry,
                    matched_words,
                    unmatched_words,
                });
            }
        }

        ranked.sort_by(|a, b| {
            a.tier
                .cmp(&b.tier)
                .then_with(|| b.score.total_cmp(&a.score))
                .then_with(|| b.matched_count.cmp(&a.matched_count))
                .then_with(|| a.path.cmp(b.path))
        });

        let mode = match ranked.first().map(|m| m.tier) {
            Some(0) => "exact",
            Some(1) => "all",
            Some(_) => "partial",
            None => "none",
        };
        let unavailable_to_caller = ranked
            .iter()
            .filter(|m| !is_available_to_caller(m.entry, caller, switches))
            .count();

        let total = ranked.len();
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(10)
            .clamp(1, 50) as usize;
        let path_filter_json = resolved_path.as_ref().map_or(Value::Null, |p| json!(p));
        let offset = if let Some(cursor) = args.get("cursor").and_then(Value::as_str) {
            let Ok(c) = serde_json::from_str::<Value>(cursor) else {
                return invalid(describe_entry, "Invalid cursor".into());
            };
            if c["version"] != version()
                || c["query"] != q
                || c["path"] != path_filter_json
                || !c["host"].is_null()
            {
                return invalid(describe_entry, "Cursor belongs to another search".into());
            }
            match c["offset"].as_u64().and_then(|n| usize::try_from(n).ok()) {
                Some(n) if n < total => n,
                _ => {
                    return invalid(describe_entry, "Invalid cursor offset".into());
                }
            }
        } else {
            0
        };

        let page: Vec<Value> = ranked
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|m| {
                let mut item = described(m.entry, detail, false, caller, switches, false, None);
                item["match"] = json!(match m.tier {
                    0 => "exact",
                    1 => "all",
                    _ => "partial",
                });
                item["matchedWords"] = json!(m.matched_words);
                item["unmatchedWords"] = json!(m.unmatched_words);
                item
            })
            .collect();

        let next = offset + page.len();
        let resources_scope = match resource_filter {
            Some(r) => json!([r]),
            None => json!("all"),
        };
        let mut result = json!({
            "depth": "search",
            "surfaceVersion": version(),
            "query": q,
            "mode": mode,
            "returned": page.len(),
            "total": total,
            "truncated": next < total,
            "entries": page,
            "coverage": {
                "fields": ["path", "name", "summary", "description", "guide"],
                "resources": resources_scope,
                "searched": searched_count,
                "ignoredWords": ignored_words,
                "notServed": not_served,
                "unavailableToCaller": unavailable_to_caller,
            }
        });
        if mode == "none" {
            result["nearest"] = json!(nearest(
                q_trimmed,
                screen_capable,
                code_mode_exposed,
                switches
            ));
            result["next"] = json!(NONE_NEXT_HINT);
        }
        if next < total {
            result["nextCursor"] = json!(
                json!({
                    "version": version(),
                    "query": q,
                    "path": path_filter_json,
                    "host": Value::Null,
                    "offset": next,
                })
                .to_string()
            );
        }
        return SurfaceResult::ok(result);
    }

    if let Some(path) = resolved_path.as_deref() {
        if let Some(e) = entry(path)
            .filter(|e| visible_in_describe(e, screen_capable, code_mode_exposed, switches))
        {
            if let Some(t) = topic {
                if e["path"] != "screen.run" {
                    return invalid(
                        describe_entry,
                        "topic is supported only for screen.run (core, tab, app, phone, errors, all)"
                            .into(),
                    );
                }
                if goat2_host_mcp_catalog::screen_target_api_topic(t).is_none() {
                    return invalid(
                        describe_entry,
                        format!(
                            "Unknown topic \"{t}\" for screen.run; use core, tab, app, phone, errors, or all"
                        ),
                    );
                }
            }
            return SurfaceResult::ok(json!({
                "depth": "path",
                "entry": described(e, path_detail, true, caller, switches, include_output_schema, topic)
            }));
        }
        if topic.is_some() {
            return invalid(
                describe_entry,
                "topic is supported only for screen.run (core, tab, app, phone, errors, all)"
                    .into(),
            );
        }
        let selected: Vec<_> = entries
            .iter()
            .filter(|e| {
                if !visible_in_describe(e, screen_capable, code_mode_exposed, switches) {
                    return false;
                }
                e["path"]
                    .as_str()
                    .is_some_and(|p| p.split('.').next() == Some(path))
            })
            .collect();
        if selected.is_empty() {
            // A name that is no path or resource is searched (GOAT 1 describe.ts:316-327).
            let search = goat2_host_mcp_catalog::unknown_name_search(path, detail, args);
            return describe_with_proposals(
                &search,
                caller,
                screen_capable,
                code_mode_exposed,
                switches,
            );
        }
        let selected: Vec<_> = selected
            .into_iter()
            .map(|e| described(e, detail, false, caller, switches, false, None))
            .collect();
        return SurfaceResult::ok(
            json!({"depth": "resource", "resource": path, "entries": selected}),
        );
    }

    let mut resources: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in entries {
        if !visible_in_describe(e, screen_capable, code_mode_exposed, switches) {
            continue;
        }
        if let Some((r, v)) = e["path"].as_str().and_then(|s| s.split_once('.')) {
            resources.entry(r).or_default().push(v);
        }
    }
    let resources: Vec<_> = resources
        .into_iter()
        .map(|(r, v)| json!({"resource": r, "verbs": v}))
        .collect();
    SurfaceResult::ok(json!({
        "depth": "surface",
        "surfaceVersion": version(),
        "resources": resources,
        "next": "Pass a resource, path, paths, or query to goat_describe."
    }))
}

#[cfg(test)]
pub(super) fn describe(
    args: &Value,
    caller: &api::Caller,
    screen_capable: bool,
    code_mode_exposed: bool,
) -> SurfaceResult {
    describe_with_proposals(
        args,
        caller,
        screen_capable,
        code_mode_exposed,
        &Switches::all_for_tests(),
    )
}

#[cfg(test)]
mod tests;
