//! Discovery visibility, rendering and query ranking.

use super::*;

fn availability(entry: &Value, caller: &api::Caller, switches: &Switches) -> Value {
    if let Some(refusal) = entry["path"]
        .as_str()
        .and_then(goat2_contracts::SlackToolTier::of_path)
        .and_then(|tier| switches.slack.refusal(tier))
    {
        return json!({"now": false, "reason": refusal.message});
    }
    if let Some(refusal) = entry["path"]
        .as_str()
        .filter(|p| goat2_contracts::is_discord_tool_path(p))
        .and_then(|_| switches.discord.refusal())
    {
        return json!({"now": false, "reason": refusal.message});
    }
    if let Some(refusal) = entry["path"]
        .as_str()
        .filter(|p| goat2_contracts::is_telegram_tool_path(p))
        .and_then(|_| switches.telegram.refusal())
    {
        return json!({"now": false, "reason": refusal.message});
    }
    if entry["path"]
        .as_str()
        .is_some_and(|p| switches.media.hides(p))
    {
        return json!({"now": false, "reason": "No configured media provider is enabled for this operation on this host."});
    }
    if !switches.artifacts
        && entry["path"]
            .as_str()
            .is_some_and(super::super::artifacts::handles)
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
        return match super::super::check_remote_external_mcp_policy(&remote, path, entry, None) {
            Ok(()) => json!({"now": true}),
            Err(err) => json!({
                "now": false,
                "reason": err.message.as_str()
            }),
        };
    }
    if let Some(client) = crate::core::mcp_ops::outside_client_for_caller(caller) {
        let path = entry["path"].as_str().unwrap_or("");
        return match super::super::check_outside_client_policy(&client, path, entry, None) {
            Ok(()) => json!({"now": true}),
            Err(err) => {
                let reason = if err.reason == "thread_credential_required" {
                    super::super::OUTSIDE_CLIENT_THREAD_REQUIRED_REASON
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

pub(super) fn is_available_to_caller(
    entry: &Value,
    caller: &api::Caller,
    switches: &Switches,
) -> bool {
    availability(entry, caller, switches)["now"] == true
}

/// Whether the `full` tool listing names `entry` (GOAT 1 toolListing.ts:74: none the caller cannot
/// use). Without a resolved caller only the host switches are known, and the worker-only
/// `thread.report_result` stays unlisted; it remains callable by name, which answers why not.
pub(in crate::mcp) fn listed_in_full(
    entry: &Value,
    caller: Option<&api::Caller>,
    switches: &Switches,
) -> bool {
    match caller {
        Some(caller) => is_available_to_caller(entry, caller, switches),
        None => {
            let path = entry["path"].as_str().unwrap_or("");
            !switches.channel_hides(path)
                && !switches.media.hides(path)
                && !switches.screen_hides(path)
                && (switches.artifacts || !super::super::artifacts::handles(path))
                && (switches.proposals || !matches!(path, "bot.propose" | "bot.proposals"))
                && path != "thread.report_result"
        }
    }
}

/// Whether goat_describe shows `e` at all. A Slack or Media tool whose host gate holds it back is
/// left out entirely (no entry, resource, nearest or search hit).
pub(super) fn visible_in_describe(
    e: &Value,
    screen_capable: bool,
    code_mode_exposed: bool,
    switches: &Switches,
) -> bool {
    let p = e["path"].as_str().unwrap_or("");
    (screen_capable || p != "screen.run")
        && (code_mode_exposed || p != "code.run")
        && !switches.channel_hides(p)
        && !switches.media.hides(p)
        && !switches.screen_hides(p)
}

pub(super) fn described(
    e: &Value,
    detail: &str,
    path: bool,
    caller: &api::Caller,
    switches: &Switches,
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
            if let Some(p) = e["path"].as_str() {
                switches.media.apply_to_described_entry(p, obj);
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
        if let Some(obj) = result.as_object_mut()
            && let Some(p) = e["path"].as_str()
        {
            switches.media.apply_to_described_entry(p, obj);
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
pub(super) fn nearest(
    query: &str,
    screen_capable: bool,
    code_mode_exposed: bool,
    switches: &Switches,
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
        .filter(|e| visible_in_describe(e, screen_capable, code_mode_exposed, switches))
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
pub(super) fn parse_query_tokens(query: &str) -> (Vec<String>, Vec<String>) {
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

pub(super) fn is_exact_match(e: &Value, raw_trimmed: &str) -> bool {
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

pub(super) fn field_tf(lower_text: &str, term: &str) -> f64 {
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

pub(super) struct EntryFields {
    pub(super) entry: &'static Value,
    pub(super) path: &'static str,
    pub(super) id_text: String,
    pub(super) summary: String,
    pub(super) description: String,
    pub(super) guide: String,
}

impl EntryFields {
    pub(super) fn from_entry(entry: &'static Value) -> Option<Self> {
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

    pub(super) fn weighted_tf(&self, term: &str) -> f64 {
        4.0 * field_tf(&self.id_text, term)
            + 2.5 * field_tf(&self.summary, term)
            + 1.5 * field_tf(&self.description, term)
            + 1.0 * field_tf(&self.guide, term)
    }
}

pub(super) struct RankedMatch {
    pub(super) tier: u8,
    pub(super) score: f64,
    pub(super) matched_count: usize,
    pub(super) path: &'static str,
    pub(super) entry: &'static Value,
    pub(super) matched_words: Vec<String>,
    pub(super) unmatched_words: Vec<String>,
}
