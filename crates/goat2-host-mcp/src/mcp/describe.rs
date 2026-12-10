//! `goat_describe` (`surface.describe`) discovery, TF-IDF ranking, Levenshtein suggestions,
//! caller availability, coverage metadata, and host-bound pagination cursors.

use std::collections::BTreeMap;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Switches {
    /// The Slack tool tiers this host's Slack connection turns on (none when it is not connected).
    pub slack: goat2_contracts::SlackToolGate,
    /// `bot.propose` / `bot.proposals`.
    pub proposals: bool,
    /// `artifact.{create,update,read,list,delete,promote}` (GOAT Artifacts P1-B; the store switch).
    pub artifacts: bool,
}

impl Switches {
    #[cfg(test)]
    pub(crate) const ALL: Self = Self {
        slack: goat2_contracts::SlackToolGate {
            connected: true,
            members: true,
            history: true,
            search: true,
        },
        proposals: true,
        artifacts: true,
    };

    pub(crate) fn of(host: &dyn crate::api::McpHost) -> Self {
        Self {
            slack: host.slack_tool_gate(),
            proposals: host.bot_proposals_enabled(),
            artifacts: host.artifacts_enabled(),
        }
    }
}

fn availability(entry: &Value, caller: &api::Caller, switches: Switches) -> Value {
    if let Some(refusal) = entry["path"]
        .as_str()
        .and_then(goat2_contracts::SlackToolTier::of_path)
        .and_then(|tier| switches.slack.refusal(tier))
    {
        return json!({"now": false, "reason": refusal.message});
    }
    if !switches.artifacts
        && entry["path"]
            .as_str()
            .is_some_and(super::artifacts::handles)
    {
        return json!({"now": false, "reason": "Artifacts are not turned on on this host."});
    }
    if !switches.proposals
        && matches!(
            entry["path"].as_str(),
            Some("bot.propose" | "bot.proposals")
        )
    {
        return json!({"now": false, "reason": "Bot proposals are disabled on this host."});
    }
    if let Some(remote) = crate::auth::active_remote_mcp() {
        let path = entry["path"].as_str().unwrap_or("");
        return match super::check_remote_external_mcp_policy(&remote, path, entry, None) {
            Ok(()) => json!({"now": true}),
            Err(err) => json!({
                "now": false,
                "reason": err.message.as_str()
            }),
        };
    }
    if let Some(client) = crate::core::mcp_ops::outside_client_for_caller(caller) {
        let path = entry["path"].as_str().unwrap_or("");
        return match super::check_outside_client_policy(&client, path, entry, None) {
            Ok(()) => json!({"now": true}),
            Err(err) => {
                let reason = if err.reason == "thread_credential_required" {
                    super::OUTSIDE_CLIENT_THREAD_REQUIRED_REASON
                } else {
                    err.message.as_str()
                };
                json!({
                    "now": false,
                    "reason": reason
                })
            }
        };
    }
    if !(entry["path"] == "thread.report_result"
        && caller.kind != goat2_contracts::ThreadKind::Worker)
    {
        json!({"now": true})
    } else {
        json!({
            "now": false,
            "reason": "Only worker threads can report results."
        })
    }
}

fn is_available_to_caller(entry: &Value, caller: &api::Caller, switches: Switches) -> bool {
    availability(entry, caller, switches)["now"] == true
}

/// Whether the `full` tool listing names `entry` (GOAT 1 toolListing.ts:74: none the caller cannot
/// use). Without a resolved caller only the host switches are known, and the worker-only
/// `thread.report_result` stays unlisted; it remains callable by name, which answers why not.
pub(super) fn listed_in_full(
    entry: &Value,
    caller: Option<&api::Caller>,
    switches: Switches,
) -> bool {
    match caller {
        Some(caller) => is_available_to_caller(entry, caller, switches),
        None => {
            let path = entry["path"].as_str().unwrap_or("");
            !switches.slack.hides(path)
                && (switches.artifacts || !super::artifacts::handles(path))
                && (switches.proposals || !matches!(path, "bot.propose" | "bot.proposals"))
                && path != "thread.report_result"
        }
    }
}

/// Whether goat_describe shows `e` at all. A Slack tool the host's Slack gate holds back is left
/// out entirely (no entry, resource, nearest or search hit), so an unconnected host carries no
/// Slack tool text.
fn visible_in_describe(
    e: &Value,
    screen_capable: bool,
    code_mode_exposed: bool,
    slack: goat2_contracts::SlackToolGate,
) -> bool {
    let p = e["path"].as_str().unwrap_or("");
    (screen_capable || p != "screen.run")
        && (code_mode_exposed || p != "code.run")
        && !slack.hides(p)
}

fn described(
    e: &Value,
    detail: &str,
    path: bool,
    caller: &api::Caller,
    switches: Switches,
    include_output_schema: bool,
    topic: Option<&str>,
) -> Value {
    let apply_screen_topic = |obj: &mut serde_json::Map<String, Value>| {
        if e["path"] == "screen.run"
            && let Some(t) = topic
            && let Some(doc) = goat2_host_mcp_catalog::screen_target_api_topic(t)
        {
            obj.insert("guide".to_owned(), json!(doc));
            obj.insert("topic".to_owned(), json!(t));
            obj.insert(
                "availableTopics".to_owned(),
                json!(goat2_host_mcp_catalog::SCREEN_TARGET_API_TOPICS),
            );
        }
    };
    if detail == "full" && path {
        let mut out = e.clone();
        if let Some(obj) = out.as_object_mut() {
            if !include_output_schema && obj.remove("outputSchema").is_some() {
                obj.insert("outputSchemaOmitted".to_owned(), json!(true));
            }
            apply_screen_topic(obj);
            obj.entry("signature".to_owned())
                .or_insert_with(|| json!(signature(e)));
            obj.insert("available".to_owned(), availability(e, caller, switches));
            if let Some(shapes) = goat2_host_mcp_catalog::shapes::argument_shapes(e) {
                obj.insert("argumentShapes".to_owned(), shapes);
            }
        }
        return out;
    }
    let mut result = json!({"path": e["path"], "name": e["name"], "summary": e["summary"]});
    if detail != "names" {
        for key in ["effect", "requires", "description", "requiresApproval"] {
            if let Some(value) = e.get(key) {
                result[key] = value.clone();
            }
        }
        result["available"] = availability(e, caller, switches);
        result["signature"] = json!(signature(e));
        if path {
            for key in ["guide", "examples"] {
                if let Some(value) = e.get(key) {
                    result[key] = value.clone();
                }
            }
            if let Some(obj) = result.as_object_mut() {
                apply_screen_topic(obj);
            }
            if let Some(shapes) = goat2_host_mcp_catalog::shapes::argument_shapes(e) {
                result["argumentShapes"] = shapes;
            }
        }
    }
    result
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

fn entry_spellings(e: &Value) -> Vec<String> {
    let mut spellings = Vec::new();
    if let Some(path) = e["path"].as_str() {
        spellings.push(path.to_lowercase());
        spellings.push(format!("goat_{}", path.replace('.', "_")).to_lowercase());
    }
    if let Some(name) = e["name"].as_str() {
        spellings.push(name.to_lowercase());
    }
    if let Some(aliases) = e["aliases"].as_array() {
        for alias in aliases.iter().filter_map(Value::as_str) {
            spellings.push(alias.to_lowercase());
        }
    }
    spellings
}

/// Top 3 nearest visible registry paths by Levenshtein edit distance across `path`, `name`,
/// generated `goat_<resource>_<verb>`, and `aliases`.
fn nearest(
    query: &str,
    screen_capable: bool,
    code_mode_exposed: bool,
    switches: Switches,
) -> Vec<&'static str> {
    let needle: String = query
        .trim()
        .to_lowercase()
        .chars()
        .take(MAX_NEAREST_CHARS)
        .collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let needle_prefix = needle.split(['.', '_']).next().unwrap_or("");
    let mut scored: Vec<(usize, bool, bool, &'static str)> = registry()
        .iter()
        .filter(|e| visible_in_describe(e, screen_capable, code_mode_exposed, switches.slack))
        .filter_map(|e| {
            let path = e["path"].as_str()?;
            let spellings = entry_spellings(e);
            let min_dist = spellings
                .iter()
                .map(|cand| levenshtein(&needle, cand))
                .min()
                .unwrap_or(usize::MAX);
            let direct_prefix = spellings
                .iter()
                .any(|cand| cand.starts_with(&needle) || needle.starts_with(cand.as_str()));
            let resource_prefix = !needle_prefix.is_empty()
                && path
                    .split('.')
                    .next()
                    .is_some_and(|r| r.eq_ignore_ascii_case(needle_prefix));
            Some((min_dist, !direct_prefix, !resource_prefix, path))
        })
        .collect();
    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(b.3))
    });
    scored
        .into_iter()
        .map(|(_, _, _, path)| path)
        .take(3)
        .collect()
}

/// Tokenize a query into deduplicated `(kept_words, ignored_stop_words)` in query order.
/// Splits dotted/underscored terms into component tokens so non-exact queries like `screen.run`
/// match components as well. If every token is a stop word, falls back to keeping all tokens.
fn parse_query_tokens(query: &str) -> (Vec<String>, Vec<String>) {
    let mut raw_tokens = Vec::new();
    for chunk in query.split_whitespace() {
        let trimmed = chunk.trim_matches(|c: char| !c.is_alphanumeric());
        if trimmed.is_empty() {
            continue;
        }
        for part in trimmed.split(['.', '_']) {
            let cleaned = part.trim_matches(|c: char| !c.is_alphanumeric());
            if cleaned.is_empty() {
                continue;
            }
            let lower = cleaned.to_lowercase();
            if !raw_tokens.contains(&lower) {
                raw_tokens.push(lower);
                if raw_tokens.len() >= MAX_QUERY_TOKENS {
                    break;
                }
            }
        }
        if raw_tokens.len() >= MAX_QUERY_TOKENS {
            break;
        }
    }
    let mut kept = Vec::new();
    let mut ignored = Vec::new();
    for tok in &raw_tokens {
        if STOP_WORDS.contains(&tok.as_str()) {
            ignored.push(tok.clone());
        } else {
            kept.push(tok.clone());
        }
    }
    if kept.is_empty() {
        (raw_tokens, Vec::new())
    } else {
        (kept, ignored)
    }
}

fn is_exact_match(e: &Value, raw_trimmed: &str) -> bool {
    if raw_trimmed.is_empty() {
        return false;
    }
    let path = e["path"].as_str();
    path.is_some_and(|p| p.eq_ignore_ascii_case(raw_trimmed))
        || path.is_some_and(|p| {
            format!("goat_{}", p.replace('.', "_")).eq_ignore_ascii_case(raw_trimmed)
        })
        || e["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(raw_trimmed))
        || e["aliases"].as_array().is_some_and(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .any(|alias| alias.eq_ignore_ascii_case(raw_trimmed))
        })
}

fn field_tf(lower_text: &str, term: &str) -> f64 {
    if lower_text.is_empty() || term.is_empty() {
        return 0.0;
    }
    let mut total_tokens = 0usize;
    let mut exact_count = 0usize;
    for tok in lower_text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
    {
        total_tokens += 1;
        if tok == term {
            exact_count += 1;
        }
    }
    if total_tokens == 0 {
        return 0.0;
    }
    if exact_count > 0 {
        (exact_count as f64) / (total_tokens as f64)
    } else if lower_text.contains(term) {
        0.5 / (total_tokens as f64)
    } else {
        0.0
    }
}

struct EntryFields {
    entry: &'static Value,
    path: &'static str,
    id_text: String,
    summary: String,
    description: String,
    guide: String,
}

impl EntryFields {
    fn from_entry(entry: &'static Value) -> Option<Self> {
        let path = entry["path"].as_str()?;
        let name = entry["name"].as_str().unwrap_or("");
        let generated = format!("goat_{}", path.replace('.', "_"));
        let aliases = entry["aliases"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        Some(Self {
            entry,
            path,
            id_text: format!("{path} {name} {generated} {aliases}").to_lowercase(),
            summary: entry["summary"].as_str().unwrap_or("").to_lowercase(),
            description: entry["description"].as_str().unwrap_or("").to_lowercase(),
            guide: entry["guide"].as_str().unwrap_or("").to_lowercase(),
        })
    }

    fn weighted_tf(&self, term: &str) -> f64 {
        4.0 * field_tf(&self.id_text, term)
            + 2.5 * field_tf(&self.summary, term)
            + 1.5 * field_tf(&self.description, term)
            + 1.0 * field_tf(&self.guide, term)
    }
}

struct RankedMatch {
    tier: u8,
    score: f64,
    matched_count: usize,
    path: &'static str,
    entry: &'static Value,
    matched_words: Vec<String>,
    unmatched_words: Vec<String>,
}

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
    switches: Switches,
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
            if let Some(e) = entry(s).filter(|e| {
                visible_in_describe(e, screen_capable, code_mode_exposed, switches.slack)
            }) {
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
            if (!code_mode_exposed && e["path"] == "code.run")
                || switches.slack.hides(e["path"].as_str().unwrap_or(""))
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
            .filter(|e| visible_in_describe(e, screen_capable, code_mode_exposed, switches.slack))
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
                if !visible_in_describe(e, screen_capable, code_mode_exposed, switches.slack) {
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
        if !visible_in_describe(e, screen_capable, code_mode_exposed, switches.slack) {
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
        Switches::ALL,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{RunId, ThreadId, ThreadKind};

    fn test_caller(kind: ThreadKind) -> api::Caller {
        api::Caller {
            process_generation: 1,
            thread_id: ThreadId::from("thr-test"),
            run_id: RunId::from("run-test"),
            kind,
        }
    }

    #[test]
    fn stop_word_stripping_tracks_ignored_and_falls_back_when_all_stop_words() {
        let (kept, ignored) = parse_query_tokens("send a message to a thread!");
        assert_eq!(kept, vec!["send", "message", "thread"]);
        assert_eq!(ignored, vec!["a", "to"]);

        let (kept_all_stop, ignored_all_stop) = parse_query_tokens("to be or is it");
        assert_eq!(kept_all_stop, vec!["to", "be", "or", "is", "it"]);
        assert!(ignored_all_stop.is_empty());

        let (dotted, _) = parse_query_tokens("screen.run");
        assert_eq!(dotted, vec!["screen", "run"]);
    }

    #[test]
    fn tfidf_ranks_thread_send_first_for_send_a_message_to_a_thread() {
        let caller = test_caller(ThreadKind::Bot);
        let res = describe(
            &json!({"query": "send a message to a thread"}),
            &caller,
            true,
            false,
        );
        let val = serde_json::to_value(res).unwrap();
        assert_eq!(val["status"], "ok");
        assert_eq!(val["value"]["mode"], "all");
        let entries = val["value"]["entries"].as_array().unwrap();
        assert_eq!(entries[0]["path"], "thread.send", "{entries:?}");
        assert_eq!(entries[0]["match"], "all");
        assert_eq!(val["value"]["coverage"]["ignoredWords"], json!(["a", "to"]));
    }

    #[test]
    fn multi_tier_retention_keeps_exact_all_and_partial_in_order() {
        let caller = test_caller(ThreadKind::Bot);
        let res = describe(
            &json!({"query": "thread.send", "limit": 50}),
            &caller,
            true,
            false,
        );
        let val = serde_json::to_value(res).unwrap();
        assert_eq!(val["value"]["mode"], "exact");
        let entries = val["value"]["entries"].as_array().unwrap();
        assert_eq!(entries[0]["path"], "thread.send");
        assert_eq!(entries[0]["match"], "exact");
        assert!(entries.iter().any(|e| e["match"] == "all"));
        assert!(entries.iter().any(|e| e["match"] == "partial"));
        let tiers: Vec<u8> = entries
            .iter()
            .map(|e| match e["match"].as_str().unwrap() {
                "exact" => 0,
                "all" => 1,
                _ => 2,
            })
            .collect();
        assert!(
            tiers.windows(2).all(|w| w[0] <= w[1]),
            "non-monotonic tiers: {tiers:?}"
        );
        for entry in entries {
            assert!(entry["matchedWords"].is_array());
            assert!(entry["unmatchedWords"].is_array());
        }
    }

    #[test]
    fn levenshtein_nearest_suggests_typos_and_hides_screen_when_incapable() {
        let send_near = nearest("thred.send", true, false, Switches::ALL);
        assert_eq!(send_near.first().copied(), Some("thread.send"));
        let launch_near = nearest("thread.launc", true, false, Switches::ALL);
        assert_eq!(launch_near.first().copied(), Some("thread.launch"));
        let screen_ok = nearest("screen.ru", true, false, Switches::ALL);
        assert_eq!(screen_ok.first().copied(), Some("screen.run"));
        let screen_hidden = nearest("screen.ru", false, false, Switches::ALL);
        assert!(!screen_hidden.contains(&"screen.run"));
    }

    #[test]
    fn availability_and_coverage_reflect_caller_kind_and_screen_gate() {
        let bot = test_caller(ThreadKind::Bot);
        let worker = test_caller(ThreadKind::Worker);

        let bot_res = serde_json::to_value(describe(
            &json!({"query": "report result", "limit": 50}),
            &bot,
            false,
            false,
        ))
        .unwrap();
        let report_entry = bot_res["value"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["path"] == "thread.report_result")
            .expect("thread.report_result present");
        assert_eq!(report_entry["available"]["now"], false);
        assert_eq!(
            report_entry["available"]["reason"],
            "Only worker threads can report results."
        );
        assert_eq!(bot_res["value"]["coverage"]["unavailableToCaller"], 1);

        // An unrelated query ("memory forget") does not match screen.run or code.run -> notServed == 0.
        let unrelated = serde_json::to_value(describe(
            &json!({"query": "memory forget"}),
            &bot,
            false,
            false,
        ))
        .unwrap();
        assert_eq!(unrelated["value"]["coverage"]["notServed"], 0);

        let screen_hidden = serde_json::to_value(describe(
            &json!({"query": "screen cell"}),
            &bot,
            false,
            true,
        ))
        .unwrap();
        assert_eq!(screen_hidden["value"]["coverage"]["notServed"], 1);
        assert!(
            screen_hidden["value"]["entries"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["path"] != "screen.run")
        );

        let worker_res = serde_json::to_value(describe(
            &json!({"path": "thread.report_result"}),
            &worker,
            true,
            false,
        ))
        .unwrap();
        assert_eq!(
            worker_res["value"]["entry"]["available"],
            json!({"now": true})
        );
    }

    #[test]
    fn proposal_availability_tracks_host_switch() {
        let caller = test_caller(ThreadKind::Bot);
        for path in ["bot.propose", "bot.proposals"] {
            for enabled in [false, true] {
                for detail in ["summary", "full"] {
                    let result = serde_json::to_value(describe_with_proposals(
                        &json!({"path":path, "detail":detail}),
                        &caller,
                        true,
                        false,
                        Switches {
                            slack: Default::default(),
                            proposals: enabled,
                            artifacts: true,
                        },
                    ))
                    .unwrap();
                    assert_eq!(result["value"]["entry"]["available"]["now"], enabled);
                    if !enabled {
                        assert!(
                            result["value"]["entry"]["available"]["reason"]
                                .as_str()
                                .is_some_and(|s| !s.is_empty())
                        );
                    }
                }
            }
        }
        let result = serde_json::to_value(describe_with_proposals(
            &json!({"query":"bot proposals", "limit":50}),
            &caller,
            true,
            false,
            Switches {
                slack: Default::default(),
                proposals: false,
                artifacts: true,
            },
        ))
        .unwrap();
        assert!(
            result["value"]["coverage"]["unavailableToCaller"]
                .as_u64()
                .unwrap()
                >= 1
        );
    }

    #[test]
    fn describe_aliases_remote_host_refusal_and_bounds() {
        let caller = test_caller(ThreadKind::Bot);
        // Resource alone and resource+verb and name/tool aliases.
        let by_resource = serde_json::to_value(describe(
            &json!({"resource": "thread"}),
            &caller,
            true,
            false,
        ))
        .unwrap();
        assert_eq!(by_resource["value"]["depth"], "resource");
        assert_eq!(by_resource["value"]["resource"], "thread");

        let by_rv = serde_json::to_value(describe(
            &json!({"resource": "thread", "verb": "send"}),
            &caller,
            true,
            false,
        ))
        .unwrap();
        assert_eq!(by_rv["value"]["depth"], "path");
        assert_eq!(by_rv["value"]["entry"]["path"], "thread.send");

        let by_name = serde_json::to_value(describe(
            &json!({"name": "goat_thread_send", "tool": "thread.send"}),
            &caller,
            true,
            false,
        ))
        .unwrap();
        assert_eq!(by_name["value"]["entry"]["path"], "thread.send");

        // Conflicting aliases, lone verb, limit 0, and oversized query are refused.
        for bad in [
            json!({"path": "thread.send", "name": "thread.list"}),
            json!({"verb": "send"}),
            json!({"query": "thread", "limit": 0}),
            json!({"query": "thread", "limit": 51}),
            json!({"query": "send", "path": "no_such_resource"}),
            json!({"query": "a".repeat(MAX_QUERY_CHARS + 1)}),
        ] {
            let res = serde_json::to_value(describe(&bad, &caller, true, false)).unwrap();
            assert_eq!(res["error"]["reason"], "invalid_params", "{bad}: {res}");
        }

        // Remote describe is not routed yet, so goat_describe takes no host (MCP-D21): one is an
        // unknown argument instead of the local catalog answered as the remote one.
        let remote = serde_json::to_value(describe(
            &json!({"query": "thread", "host": "mac-studio"}),
            &caller,
            true,
            false,
        ))
        .unwrap();
        assert_eq!(remote["error"]["reason"], "invalid_params", "{remote}");
        assert!(
            entry("surface.describe").unwrap()["inputSchema"]["properties"]
                .get("host")
                .is_none()
        );
    }

    #[test]
    fn tier1_describe_full_fits_under_antigravity_8kib_cap_for_all_entries() {
        let caller = test_caller(ThreadKind::Bot);
        let mut worst: (usize, String) = (0, String::new());
        let mut over_cap = Vec::new();
        for e in registry() {
            let path = e["path"].as_str().expect("path");
            let res = describe(
                &json!({"path": path, "detail": "full"}),
                &caller,
                true,
                true,
            );
            let wire = serde_json::to_string(&res).expect("serialize");
            if wire.len() > worst.0 {
                worst = (wire.len(), path.to_owned());
            }
            if wire.len() > 7_500 {
                over_cap.push((path.to_owned(), wire.len()));
            }
            // R1-L2: the opt-in outputSchema must fit too (project.* was truncated at 8 KiB).
            let with_output = serde_json::to_string(&describe(
                &json!({"path": path, "detail": "full", "includeOutputSchema": true}),
                &caller,
                true,
                true,
            ))
            .expect("serialize");
            if with_output.len() > 7_500 {
                over_cap.push((format!("{path} +outputSchema"), with_output.len()));
            }
            if path == "screen.run" {
                assert!(
                    wire.len() <= 5_500,
                    "screen.run default detail:full exceeded 5,500 B budget: {} B",
                    wire.len()
                );
            }
        }
        assert!(
            over_cap.is_empty(),
            "goat_describe detail:full exceeded 7,500 B Antigravity safety ratchet (worst {} = {} B): {:?}",
            worst.1,
            worst.0,
            over_cap
        );
    }

    /// Wire text an Antigravity caller reads for a describe answer after the outbound cap.
    fn antigravity_wire(result: SurfaceResult) -> (String, Value) {
        let cap = super::super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES;
        let out = super::super::tool_result_with_cap(fit_described_paths_to_cap(result, cap), cap)
            .expect("tool result");
        let content = serde_json::to_value(&out.content).expect("content");
        let text = content[0]["text"].as_str().expect("text").to_owned();
        let value = serde_json::from_str(&text).expect("json");
        (text, value)
    }

    #[test]
    fn paths_describe_over_the_antigravity_cap_defers_whole_entries_instead_of_truncating() {
        let caller = test_caller(ThreadKind::Bot);
        let requested = ["project.update", "project.create", "thread.read"];
        let raw = describe(
            &json!({"paths": requested, "detail": "full", "includeOutputSchema": true}),
            &caller,
            true,
            true,
        );
        let raw_bytes = serde_json::to_string(&raw).expect("serialize").len();
        assert!(
            raw_bytes > super::super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES,
            "fixture must exceed the 8 KiB cap: {raw_bytes} B"
        );
        let (text, wire) = antigravity_wire(raw);
        assert!(wire.get("truncated").is_none(), "truncated preview: {text}");
        assert!(text.len() <= super::super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
        let value = &wire["value"];
        let kept: Vec<&str> = value["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .map(|e| e["path"].as_str().expect("path"))
            .collect();
        let deferred: Vec<&str> = value["deferred"]
            .as_array()
            .expect("deferred")
            .iter()
            .map(|p| p.as_str().expect("path"))
            .collect();
        assert_eq!(kept.first(), Some(&"project.update"), "{text}");
        assert!(deferred.contains(&"project.create"), "{text}");
        let mut seen: Vec<&str> = requested
            .iter()
            .copied()
            .filter(|p| kept.contains(p) || deferred.contains(p))
            .collect();
        seen.dedup();
        assert_eq!(seen, requested, "every requested path is kept or deferred");
        assert_eq!(kept.len() + deferred.len(), requested.len());
        for entry in value["entries"].as_array().expect("entries") {
            assert!(entry["outputSchema"].is_object(), "kept entries stay whole");
        }
        let next = value["next"].as_str().expect("next hint");
        assert!(next.contains("deferred"), "{next}");
    }

    #[test]
    fn paths_describe_fitting_or_single_oversized_stays_unchanged() {
        let caller = test_caller(ThreadKind::Bot);
        let cap = super::super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES;
        for args in [
            json!({"paths": ["thread.read", "thread.send"], "detail": "full"}),
            json!({"paths": ["screen.run"], "detail": "full", "topic": "all"}),
            json!({"path": "project.update", "detail": "full", "includeOutputSchema": true}),
        ] {
            let raw = describe(&args, &caller, true, true);
            let before = serde_json::to_string(&raw).expect("serialize");
            let after =
                serde_json::to_string(&fit_described_paths_to_cap(raw, cap)).expect("serialize");
            assert_eq!(before, after, "{args}");
        }
    }

    #[test]
    fn tier1_circuit_key_remote_host_paths_advertise_host_in_schema() {
        let missing: Vec<&str> = [
            "thread.launch",
            "thread.read",
            "thread.send",
            "thread.status",
            "thread.list",
            "thread.search",
            "thread.wait",
            "thread.unwatch",
            "thread.interrupt",
            "thread.stop",
            "task.create",
            "task.read",
            "task.cancel",
            "host.status",
            "host.diagnostics",
            "environment.usage",
            "environment.settings_read",
            "environment.settings_update",
            "provider.list",
            "provider.diagnose",
            "provider.addable_list",
            "provider.set_enabled",
            "provider.update",
            "provider.set_default",
        ]
        .into_iter()
        .filter(|path| {
            let e = entry(path).unwrap_or_else(|| panic!("missing catalog entry {path}"));
            e["inputSchema"]["properties"].get("host").is_none()
        })
        .collect();
        assert!(
            missing.is_empty(),
            "circuit_key_for_call remote-host paths missing `host` property in catalog inputSchema: {missing:?}"
        );
    }

    #[test]
    fn tier1_describe_output_schema_opt_in_and_screen_topics_work() {
        let caller = test_caller(ThreadKind::Bot);

        // Default detail:"full" omits outputSchema and sets outputSchemaOmitted:true.
        let omitted = serde_json::to_value(describe(
            &json!({"path": "project.update", "detail": "full"}),
            &caller,
            true,
            true,
        ))
        .unwrap();
        assert_eq!(omitted["status"], "ok");
        assert!(omitted["value"]["entry"].get("outputSchema").is_none());
        assert_eq!(omitted["value"]["entry"]["outputSchemaOmitted"], true);

        // Additive opt-in includeOutputSchema:true restores full outputSchema.
        let included = serde_json::to_value(describe(
            &json!({"path": "project.update", "detail": "full", "includeOutputSchema": true}),
            &caller,
            true,
            true,
        ))
        .unwrap();
        assert_eq!(included["status"], "ok");
        assert!(included["value"]["entry"]["outputSchema"].is_object());
        assert!(
            included["value"]["entry"]
                .get("outputSchemaOmitted")
                .is_none()
        );

        // screen.run topic queries return topic-specific guides under 7,500 B (except "all").
        for (topic, needle) in [
            ("core", "interface TargetBase"),
            ("tab", "Tab.fillSecret"),
            ("app", "App.selectText"),
            ("errors", "Done.verdict"),
            ("all", "contract screen-target/36"),
        ] {
            let res = describe(
                &json!({"path": "screen.run", "detail": "full", "topic": topic}),
                &caller,
                true,
                true,
            );
            let wire = serde_json::to_string(&res).unwrap();
            let val = serde_json::to_value(&res).unwrap();
            assert_eq!(val["status"], "ok", "topic={topic}: {val}");
            assert_eq!(val["value"]["entry"]["topic"], topic);
            let guide = val["value"]["entry"]["guide"].as_str().unwrap();
            assert!(guide.contains(needle), "topic={topic} missing `{needle}`");
            if topic != "all" {
                assert!(
                    wire.len() <= 7_500,
                    "screen.run topic={topic} exceeded 7,500 B cap: {} B",
                    wire.len()
                );
            }
        }

        // Unknown topic or topic on non-screen.run path returns invalid_params.
        for bad in [
            json!({"path": "screen.run", "detail": "full", "topic": "bogus"}),
            json!({"path": "thread.send", "detail": "full", "topic": "tab"}),
            json!({"query": "screen", "topic": "tab"}),
        ] {
            let res = serde_json::to_value(describe(&bad, &caller, true, true)).unwrap();
            assert_eq!(res["error"]["reason"], "invalid_params", "{bad}: {res}");
        }
    }
}
