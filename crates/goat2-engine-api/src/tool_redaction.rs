//! Unified tool-call argument, metadata, and output redaction policy shared across engine drivers
//! (Codex, ACP, Claude).
//!
//! Combines per-session exact-match secrets (the GOAT MCP bearer token, the instance's private
//! home directory, and redactable external MCP server secrets) with the single shared credential
//! ruleset (`goat2-secret-redaction` over `packages/secret-redaction/rules.json`).

pub mod unified_diff;

use std::collections::BTreeMap;
use std::path::Path;

use goat2_contracts::{
    COMPACT_TOOL_OUTPUT_MAX_BYTES, CompactToolOutput, ScreenRunMeta, TurnItemBody,
};
use serde_json::{Map, Value};

/// Replacement marker for session-owned credentials (GOAT MCP bearer token, external MCP secrets).
pub const REDACTED_CREDENTIAL: &str = "[redacted]";
/// Replacement marker for a provider instance's private home directory.
pub const REDACTED_HOME: &str = "<instance home>";

/// Exact-match session secret redactor paired with the shared `goat2-secret-redaction` ruleset.
#[derive(Debug, Clone, Default)]
pub struct ToolRedaction {
    /// `(secret, replacement)`, sorted longest-first and deduplicated by needle.
    needles: Vec<(String, &'static str)>,
}

impl ToolRedaction {
    /// Builds a redactor from the session's GOAT MCP `bearer_token` and optional private `home`
    /// directory (replaced both as given and canonicalized).
    pub fn new(bearer_token: &str, home: Option<&Path>) -> Self {
        let mut home_paths = Vec::new();
        if let Some(home) = home {
            let canonical = std::fs::canonicalize(home).ok();
            for path in [Some(home.to_path_buf()), canonical].into_iter().flatten() {
                let path = path.to_string_lossy().trim_end_matches('/').to_owned();
                if !path.is_empty() {
                    home_paths.push(path);
                }
            }
        }
        Self::from_paths(bearer_token, &home_paths)
    }

    /// Builds a redactor from `bearer_token` and already-resolved `home_paths`.
    pub fn from_paths(bearer_token: &str, home_paths: &[String]) -> Self {
        let mut needles: Vec<(String, &'static str)> = Vec::new();
        if !bearer_token.is_empty() {
            needles.push((bearer_token.to_owned(), REDACTED_CREDENTIAL));
        }
        for path in home_paths.iter().filter(|p| !p.is_empty()) {
            needles.push((path.clone(), REDACTED_HOME));
        }
        Self::sort_and_dedup(&mut needles);
        Self { needles }
    }

    /// Adds additional exact-match secret needles (e.g. redactable external MCP server secrets),
    /// maintaining longest-first order and deduplication.
    pub fn with_extra_secrets<'a>(mut self, secrets: impl IntoIterator<Item = &'a str>) -> Self {
        for secret in secrets {
            if !secret.is_empty() {
                self.needles.push((secret.to_owned(), REDACTED_CREDENTIAL));
            }
        }
        Self::sort_and_dedup(&mut self.needles);
        self
    }

    fn sort_and_dedup(needles: &mut Vec<(String, &'static str)>) {
        needles.sort_by(|(a, _), (b, _)| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        needles.dedup_by(|a, b| a.0 == b.0);
    }

    /// The sorted, deduplicated `(needle, replacement)` pairs (for chunk-aware stream scrubbers).
    pub fn needles(&self) -> &[(String, &'static str)] {
        &self.needles
    }

    /// Replaces the session's own exact-match secrets (bearer token, instance home, extra secrets)
    /// in a single longest-first pass so replacement text is never re-scanned.
    pub fn replace_all(&self, text: &str) -> String {
        goat2_secret_redaction::redact_exact_pairs_sorted(text, &self.needles)
    }

    /// Replaces the session's own exact-match secrets in every string and object key of `value`,
    /// keeping colliding redacted keys apart.
    pub fn value_in_place(&self, value: &mut Value) {
        if self.needles.is_empty() {
            return;
        }
        match value {
            Value::String(s) if self.needles.iter().any(|(n, _)| s.contains(n.as_str())) => {
                *s = self.replace_all(s);
            }
            Value::Array(items) => items.iter_mut().for_each(|v| self.value_in_place(v)),
            Value::Object(map) => {
                for (key, mut v) in std::mem::take(map) {
                    self.value_in_place(&mut v);
                    goat2_secret_redaction::insert_apart(map, self.replace_all(&key), v);
                }
            }
            _ => {}
        }
    }

    /// Applies both session-exact needles and the shared `goat2-secret-redaction` JSON credential
    /// ruleset to `value`; returns `true` if anything changed.
    pub fn scrub_value(&self, value: &mut Value) -> bool {
        let before = value.clone();
        self.value_in_place(value);
        goat2_secret_redaction::redact_json_credentials(value);
        *value != before
    }

    /// Scrubs a `goat_call` target object key-by-key: if `"path"` changes under session or shared
    /// credential rules, drops the whole target (`Value::Null`); any other changed key is removed
    /// alone so `path` and unrelated safe keys survive. A non-object non-null input that changes
    /// is dropped (`Value::Null`).
    pub fn scrub_target(&self, input: &mut Value) {
        let Value::Object(map) = input else {
            if !input.is_null() && self.scrub_value(input) {
                *input = Value::Null;
            }
            return;
        };
        let mut changed = Vec::new();
        for (key, value) in map.iter() {
            let mut alone = Value::Object(Map::from_iter([(key.clone(), value.clone())]));
            if self.scrub_value(&mut alone) {
                changed.push(key.clone());
            }
        }
        if changed.iter().any(|key| key == "path") {
            *input = Value::Null;
            return;
        }
        for key in changed {
            map.remove(&key);
        }
    }

    /// Scrubs `ScreenRunMeta` fields fail-closed: drops `title`, `cell_id`, `error_code`,
    /// `targets[]` entries, or `steps[]` entries if session or shared credential rules modify them.
    fn scrub_screen_run_meta(&self, meta: &mut ScreenRunMeta) -> bool {
        let mut changed = false;
        if meta
            .title
            .as_deref()
            .is_some_and(|t| self.scrub_text(t) != t)
        {
            meta.title = None;
            changed = true;
        }
        if meta
            .cell_id
            .as_deref()
            .is_some_and(|s| self.scrub_text(s) != s)
        {
            meta.cell_id = None;
            changed = true;
        }
        if meta
            .error_code
            .as_deref()
            .is_some_and(|s| self.scrub_text(s) != s)
        {
            meta.error_code = None;
            changed = true;
        }
        if let Some(targets) = meta.targets.as_mut() {
            let before = targets.len();
            targets.retain(|t| {
                self.scrub_text(&t.label) == t.label
                    && t.bundle_id
                        .as_deref()
                        .is_none_or(|b| self.scrub_text(b) == b)
            });
            if targets.len() != before {
                changed = true;
            }
            if targets.is_empty() {
                meta.targets = None;
            }
        }
        if let Some(steps) = meta.steps.as_mut() {
            let before = steps.len();
            steps.retain(|s| self.scrub_text(s) == *s);
            if steps.len() != before {
                changed = true;
            }
            if steps.is_empty() {
                meta.steps = None;
            }
        }
        if !meta.extra.is_empty() {
            meta.extra.clear();
            changed = true;
        }
        changed
    }

    /// Scrubs compact tool output metadata in place, keeping it only while it still parses as
    /// [CompactToolOutput] within [COMPACT_TOOL_OUTPUT_MAX_BYTES].
    ///
    /// - `inner_calls` (`args_summary`, `summary`) are scrubbed in-place with [Self::scrub_text]
    ///   so the decomposed call list survives even when a secret inside an argument is redacted.
    /// - `screen_run` (`title`, `targets[].label`) is scrubbed fail-closed: any title or target
    ///   changed by secret redaction is dropped rather than rendered with `[REDACTED]`.
    pub fn scrub_output_meta(&self, output_meta: &mut Option<Box<CompactToolOutput>>) {
        let Some(meta) = output_meta.as_deref_mut() else {
            return;
        };
        let mut pre_changed = false;
        if let Some(calls) = meta.inner_calls.as_mut() {
            for call in calls.iter_mut() {
                if let Some(args) = call.args_summary.as_mut() {
                    let scrubbed = self.scrub_text(args);
                    if scrubbed != *args {
                        *args = scrubbed;
                        pre_changed = true;
                    }
                }
                if let Some(summary) = call.summary.as_mut() {
                    let scrubbed = self.scrub_text(summary);
                    if scrubbed != *summary {
                        *summary = scrubbed;
                        pre_changed = true;
                    }
                }
            }
        }
        let had_screen_run = meta.screen_run.is_some();
        if let Some(mut sr) = meta.screen_run.take() {
            let sr_changed = self.scrub_screen_run_meta(&mut sr);
            meta.screen_run = goat2_contracts::sanitize_screen_run_meta(&sr);
            if sr_changed || meta.screen_run.is_none() {
                pre_changed = true;
            }
        }
        if had_screen_run && meta.screen_run.is_none() && *meta == CompactToolOutput::default() {
            *output_meta = None;
            return;
        }
        let mut value = serde_json::to_value(&*meta).unwrap_or(Value::Null);
        let value_changed = self.scrub_value(&mut value);
        if !pre_changed && !value_changed {
            return;
        }
        *output_meta = serde_json::from_value::<CompactToolOutput>(value)
            .ok()
            .filter(|meta| {
                goat2_contracts::compact_tool_output_bytes(meta) <= COMPACT_TOOL_OUTPUT_MAX_BYTES
            })
            .map(Box::new);
    }

    /// Validates a compact tool output JSON value against session and shared credential rules,
    /// dropping it whole (`None`) if any secret rule modifies it.
    ///
    /// - `innerCalls` (`argsSummary`, `summary`) are scrubbed in-place with [Self::scrub_text]
    ///   first so the inner-call list stays intact when a single arg/summary contains a secret.
    /// - `screenRun` (`title`, `targets[].label`) is scrubbed fail-closed first (dropping any
    ///   changed title/target, or `screenRun` altogether if empty).
    pub fn scrub_output_meta_drop_if_changed(
        &self,
        mut compact: Value,
    ) -> Option<Box<CompactToolOutput>> {
        if let Value::Object(map) = &mut compact {
            if let Some(Value::Array(calls)) = map.get_mut("innerCalls") {
                for call in calls.iter_mut() {
                    if let Value::Object(obj) = call {
                        for key in ["argsSummary", "summary"] {
                            if let Some(Value::String(text)) = obj.get_mut(key) {
                                *text = self.scrub_text(text);
                            }
                        }
                    }
                }
            }
            if let Some(sr_val) = map.remove("screenRun")
                && let Ok(mut sr) = serde_json::from_value::<ScreenRunMeta>(sr_val)
            {
                self.scrub_screen_run_meta(&mut sr);
                if let Some(clean) = goat2_contracts::sanitize_screen_run_meta(&sr)
                    && let Ok(clean_val) = serde_json::to_value(&clean)
                {
                    map.insert("screenRun".into(), clean_val);
                }
            }
            if map.is_empty() {
                return None;
            }
        }
        if self.scrub_value(&mut compact) {
            return None;
        }
        serde_json::from_value::<CompactToolOutput>(compact)
            .ok()
            .filter(|meta| {
                goat2_contracts::compact_tool_output_bytes(meta) <= COMPACT_TOOL_OUTPUT_MAX_BYTES
            })
            .map(Box::new)
    }

    /// Scrubs an MCP `DynamicTool` body's target (`input`), compact metadata (`output_meta`),
    /// and summary (`tool_summary`).
    pub fn scrub_mcp_body(&self, body: &mut TurnItemBody) {
        let TurnItemBody::DynamicTool {
            tool_name,
            input,
            output_meta,
            tool_summary,
            ..
        } = body
        else {
            return;
        };
        self.scrub_target(input);
        self.scrub_output_meta(output_meta);
        if goat2_contracts::is_screen_tool_call(tool_name.as_deref(), input) {
            *tool_summary = output_meta
                .as_deref()
                .and_then(|m| m.screen_run.as_ref())
                .and_then(goat2_contracts::format_screen_run_summary)
                .filter(|s| self.scrub_text(s) == *s);
        } else if goat2_contracts::is_code_run_tool_call(tool_name.as_deref(), input) {
            if let Some(meta) = output_meta.as_deref()
                && let Some(calls) = meta.inner_calls.as_deref()
            {
                let total = meta
                    .inner_calls_total
                    .as_ref()
                    .and_then(|n| n.as_u64())
                    .and_then(|n| u32::try_from(n).ok());
                let safe_title = input.get("title").and_then(Value::as_str);
                *tool_summary = goat2_contracts::format_code_run_summary(calls, total, safe_title)
                    .map(|s| self.scrub_text(&s));
            } else if let Some(summary) = tool_summary.as_mut() {
                *summary = self.scrub_text(summary);
            }
        } else if let Some(summary) = tool_summary.as_mut() {
            *summary = self.scrub_text(summary);
        }
    }

    /// Scrubs arbitrary text (summaries, titles, labels) through session needles and the shared
    /// `goat2-secret-redaction` text rules.
    pub fn scrub_text(&self, text: &str) -> String {
        self.scrub_output_text(text)
    }

    /// Validates and scrubs a single-line cell title fail-closed: returns `None` if invalid or if
    /// session/shared secret redaction modifies the title.
    pub fn scrub_safe_cell_title(&self, raw: Option<&str>) -> Option<String> {
        let valid = goat2_contracts::validate_safe_cell_title_str(raw)?;
        (self.scrub_text(&valid) == valid).then_some(valid)
    }

    /// Scrubs tool output text through session needles and the shared `goat2-secret-redaction`
    /// text rules.
    pub fn scrub_output_text(&self, text: &str) -> String {
        let text = if self.needles.iter().any(|(n, _)| text.contains(n.as_str())) {
            self.replace_all(text)
        } else {
            text.to_owned()
        };
        goat2_secret_redaction::redact_text(&text)
    }

    /// Scrubs a tool's output JSON value through session needles and shared credential rules.
    pub fn scrub_output_value(&self, value: &mut Value) {
        self.value_in_place(value);
        goat2_secret_redaction::redact_json_credentials(value);
    }
}

/// Redacts a unified diff patch through `redact` and keeps its line count and `+`/`-`/` ` prefixes.
///
/// 1. The old and the new side of each hunk are read whole and unchanged, so a secret over several
///    lines is found, also when it shares a line with the other side ([scrub_hunk]).
/// 2. Each body line is read without its prefix: a rule that does not match after a `-` still finds a
///    key at the first column of a deleted line.
/// 3. Header lines, and the assembled patch at the end, are read as they are.
pub fn scrub_unified_patch_with(patch: &str, mut redact: impl FnMut(&str) -> String) -> String {
    let mut lines: Vec<String> = patch.split('\n').map(str::to_owned).collect();
    let mut body = Vec::new();
    for at in 0..lines.len() {
        let line = &lines[at];
        let header = ["--- ", "+++ ", "diff --git ", "@@ "]
            .iter()
            .any(|start| line.starts_with(start));
        if !header && line.starts_with(['+', '-', ' ']) {
            body.push(at);
            continue;
        }
        if header {
            scrub_hunk(&mut lines, &std::mem::take(&mut body), &mut redact);
        }
        lines[at] = redact(&lines[at]);
    }
    scrub_hunk(&mut lines, &body, &mut redact);
    redact(&lines.join("\n"))
}

/// Scrubs the body lines (indices into `lines`) of one hunk. Both sides are compared before any
/// line changes: redacting the first line of a private key alone would hide the rest of it from the
/// rule that reads the key whole. When a secret collapses into fewer lines, every line it covered
/// becomes the marker, so nothing of it stays and the hunk keeps its counts.
fn scrub_hunk(lines: &mut [String], body: &[usize], redact: &mut dyn FnMut(&str) -> String) {
    let marker = goat2_secret_redaction::replacement();
    let mut changed: BTreeMap<usize, String> = BTreeMap::new();
    for prefix in ['-', '+'] {
        let side: Vec<usize> = body
            .iter()
            .copied()
            .filter(|&at| lines[at].starts_with([' ', prefix]))
            .collect();
        let before: Vec<&str> = side.iter().map(|&at| &lines[at][1..]).collect();
        let view = before.join("\n");
        let scrubbed = redact(&view);
        if scrubbed == view {
            continue;
        }
        let after: Vec<&str> = scrubbed.split('\n').collect();
        let same_count = before.len() == after.len();
        let span = if same_count {
            0..before.len()
        } else {
            changed_span(&before, &after)
        };
        for at in span {
            let text = if same_count { after[at] } else { marker };
            if text != before[at] {
                changed
                    .entry(side[at])
                    // A context line both sides changed differently keeps neither half.
                    .and_modify(|kept| {
                        if kept != text {
                            marker.clone_into(kept);
                        }
                    })
                    .or_insert_with(|| text.to_owned());
            }
        }
    }
    for &at in body {
        let text = redact(changed.get(&at).map_or(&lines[at][1..], String::as_str));
        lines[at].replace_range(1.., &text);
    }
}

/// The lines of `before` that `after` does not begin or end with, or all of them when none stands out.
fn changed_span(before: &[&str], after: &[&str]) -> std::ops::Range<usize> {
    let start = before.iter().zip(after).take_while(|(a, b)| a == b).count();
    let kept_end = before[start..]
        .iter()
        .rev()
        .zip(after[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let end = before.len() - kept_end;
    if start < end {
        start..end
    } else {
        0..before.len()
    }
}

/// `path` as git writes it in a diff header: in double quotes with C escapes when it holds a quote,
/// a backslash or a control character, else unchanged.
pub fn quote_diff_path(path: &str) -> String {
    let mut quoted = String::with_capacity(path.len());
    let mut needs = false;
    for c in path.chars() {
        let code = c as u32;
        let escaped = match c {
            '"' | '\\' => format!("\\{c}"),
            '\t' => "\\t".into(),
            '\n' => "\\n".into(),
            '\r' => "\\r".into(),
            _ if code < 0x20 || code == 0x7f => format!("\\{code:03o}"),
            _ => c.to_string(),
        };
        needs |= escaped.len() != c.len_utf8() || !escaped.starts_with(c);
        quoted.push_str(&escaped);
    }
    if needs {
        format!("\"{quoted}\"")
    } else {
        path.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scrub_target_drops_secret_path_and_strips_secret_auxiliary_keys() {
        let redaction = ToolRedaction::new("tok-0123456789", None);

        let mut bad_path = json!({"path": "html.render tok-0123456789", "title": "ok"});
        redaction.scrub_target(&mut bad_path);
        assert_eq!(bad_path, Value::Null);

        let mut bad_aux = json!({"path": "html.render", "apiKey": "secret-val", "title": "ok"});
        redaction.scrub_target(&mut bad_aux);
        assert_eq!(bad_aux, json!({"path": "html.render", "title": "ok"}));
    }

    #[test]
    fn scrub_output_meta_drop_if_changed_rejects_shared_ruleset_secrets() {
        let redaction = ToolRedaction::new("tok-0123456789", None);
        assert!(
            redaction
                .scrub_output_meta_drop_if_changed(
                    json!({"threadId": "thr-1", "token": "not-the-session-token"})
                )
                .is_none()
        );
        assert!(
            redaction
                .scrub_output_meta_drop_if_changed(json!({"threadId": "thr-1"}))
                .is_some()
        );
    }

    #[test]
    fn scrub_output_meta_scrubs_inner_calls_in_place_and_keeps_list_intact() {
        let redaction = ToolRedaction::new("tok-0123456789", None);
        let gh_token = format!("ghp_{}", "A".repeat(36));
        let raw = json!({
            "innerCalls": [
                {
                    "path": "thread.read",
                    "status": "completed",
                    "argsSummary": "bearer=tok-0123456789",
                    "summary": format!("loaded {gh_token}")
                },
                {
                    "path": "pr.list",
                    "status": "completed",
                    "argsSummary": "state=open",
                    "summary": "2 PRs"
                }
            ],
            "innerCallsTotal": 2
        });

        // In-place scrub_output_meta
        let mut meta = Some(Box::new(
            serde_json::from_value::<CompactToolOutput>(raw.clone()).unwrap(),
        ));
        redaction.scrub_output_meta(&mut meta);
        let calls = meta
            .as_deref()
            .and_then(|m| m.inner_calls.as_deref())
            .expect("inner_calls kept");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].args_summary.as_deref(), Some("bearer=[redacted]"));
        assert_eq!(calls[0].summary.as_deref(), Some("loaded [REDACTED]"));
        assert_eq!(calls[1].args_summary.as_deref(), Some("state=open"));

        // Drop-if-changed variant also preserves in-place scrubbed innerCalls
        let kept = redaction
            .scrub_output_meta_drop_if_changed(raw)
            .expect("innerCalls kept after in-place scrub");
        let calls = kept.inner_calls.as_deref().expect("inner_calls");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].args_summary.as_deref(), Some("bearer=[redacted]"));
        assert_eq!(calls[0].summary.as_deref(), Some("loaded [REDACTED]"));
    }

    #[test]
    fn scrub_output_meta_scrubs_screen_run_fail_closed() {
        let redaction = ToolRedaction::new("tok-0123456789", None);
        let gh_token = format!("ghp_{}", "B".repeat(36));
        let raw = json!({
            "screenRun": {
                "title": format!("Inspect {gh_token}"),
                "actionCount": 2,
                "steps": ["click", "read"],
                "targets": [
                    {"kind": "app", "label": "Safari", "bundleId": "com.apple.Safari"},
                    {"kind": "tab", "label": "tok-0123456789.internal.test"}
                ]
            }
        });

        let mut meta = Some(Box::new(
            serde_json::from_value::<CompactToolOutput>(raw.clone()).unwrap(),
        ));
        redaction.scrub_output_meta(&mut meta);
        let sr = meta
            .as_deref()
            .and_then(|m| m.screen_run.as_ref())
            .expect("screen_run kept with safe fields");
        assert_eq!(sr.title, None, "title with secret must be dropped");
        let targets = sr.targets.as_deref().expect("safe target kept");
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].label, "Safari");
        assert_eq!(sr.action_count.as_ref().and_then(|n| n.as_u64()), Some(2));

        // Drop-if-changed variant behaves identically for screenRun
        let kept = redaction
            .scrub_output_meta_drop_if_changed(raw)
            .expect("safe screenRun fields kept");
        let sr = kept.screen_run.as_ref().expect("screen_run");
        assert_eq!(sr.title, None);
        assert_eq!(sr.targets.as_deref().map(|t| t.len()), Some(1));

        // When title was the only screenRun field and had a secret, output_meta drops to None.
        let title_only = json!({"screenRun": {"title": "Check tok-0123456789"}});
        let mut meta_only = Some(Box::new(
            serde_json::from_value::<CompactToolOutput>(title_only.clone()).unwrap(),
        ));
        redaction.scrub_output_meta(&mut meta_only);
        assert!(meta_only.is_none());
        assert!(
            redaction
                .scrub_output_meta_drop_if_changed(title_only)
                .is_none()
        );
    }

    #[test]
    fn scrub_mcp_body_rederives_screen_and_code_run_summaries() {
        let redaction = ToolRedaction::new("tok-0123456789", None);
        let mut screen_body = TurnItemBody::DynamicTool {
            tool_name: Some("goat_screen_run".into()),
            input: Value::Null,
            output: None,
            output_omitted: None,
            tool_summary: Some("Check tok-0123456789 · Safari · 1 action (click)".into()),
            output_meta: Some(Box::new(
                serde_json::from_value(json!({
                    "screenRun": {
                        "title": "Check tok-0123456789",
                        "actionCount": 1,
                        "steps": ["click"],
                        "targets": [{"kind": "app", "label": "Safari"}]
                    }
                }))
                .unwrap(),
            )),
        };
        redaction.scrub_mcp_body(&mut screen_body);
        let TurnItemBody::DynamicTool {
            tool_summary,
            output_meta,
            ..
        } = &screen_body
        else {
            unreachable!()
        };
        assert_eq!(tool_summary.as_deref(), Some("Safari · 1 action (click)"));
        assert_eq!(
            output_meta
                .as_deref()
                .and_then(|m| m.screen_run.as_ref())
                .and_then(|sr| sr.title.as_deref()),
            None
        );

        let mut code_body = TurnItemBody::DynamicTool {
            tool_name: Some("goat_run".into()),
            input: json!({"path": "code.run", "title": "Inspect tok-0123456789"}),
            output: None,
            output_omitted: None,
            tool_summary: Some("Inspect tok-0123456789 · 1 call (thread.read)".into()),
            output_meta: Some(Box::new(
                serde_json::from_value(json!({
                    "innerCalls": [
                        {"path": "thread.read", "status": "completed", "argsSummary": "tok-0123456789"}
                    ],
                    "innerCallsTotal": 1
                }))
                .unwrap(),
            )),
        };
        redaction.scrub_mcp_body(&mut code_body);
        let TurnItemBody::DynamicTool {
            input,
            tool_summary,
            output_meta,
            ..
        } = &code_body
        else {
            unreachable!()
        };
        assert_eq!(input, &json!({"path": "code.run"}));
        assert_eq!(tool_summary.as_deref(), Some("1 call (thread.read)"));
        assert_eq!(
            output_meta
                .as_deref()
                .and_then(|m| m.inner_calls.as_deref())
                .and_then(|c| c.first())
                .and_then(|c| c.args_summary.as_deref()),
            Some("[redacted]")
        );
    }

    #[test]
    fn a_patch_keeps_its_shape_and_loses_every_form_of_a_secret() {
        let redaction = ToolRedaction::new("tok-0123456789", None);
        let scrub = |patch: &str| scrub_unified_patch_with(patch, |t| redaction.scrub_text(t));
        // A removed line starts with a dash, which would hide a key at its first column.
        let key = "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789";
        let patch = format!("--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n ok\n-{key}\n+tok-0123456789");
        let scrubbed = scrub(&patch);
        assert!(
            !scrubbed.contains(key) && !scrubbed.contains("tok-0123456789"),
            "{scrubbed}"
        );
        assert_eq!(scrubbed.lines().count(), patch.lines().count());
        assert_eq!(scrub("@@ -1 +1 @@\n-old\n+new"), "@@ -1 +1 @@\n-old\n+new");
    }

    /// The rules turn a whole private key into one marker, so the hunk would lose lines: every line
    /// of the key is replaced instead.
    #[test]
    fn a_private_key_that_collapses_leaves_no_line_behind() {
        let body = "MIIEpAIBAAKCAQEA0123456789abcdefABCDEF";
        let patch = format!(
            "@@ -1,2 +1,6 @@\n before\n+-----BEGIN RSA PRIVATE KEY-----\n+{body}\n+{body}\n+-----END RSA PRIVATE KEY-----\n after"
        );
        let scrubbed = scrub_unified_patch_with(&patch, goat2_secret_redaction::redact_text);
        assert!(!scrubbed.contains(body), "{scrubbed}");
        assert_eq!(
            scrubbed.lines().count(),
            patch.lines().count(),
            "{scrubbed}"
        );
        assert!(
            scrubbed.contains(" before") && scrubbed.contains(" after"),
            "{scrubbed}"
        );
    }

    /// The first line of the key is context, so each side needs it to find its own body.
    #[test]
    fn both_bodies_of_a_replaced_private_key_go() {
        let (old, new) = ("A".repeat(40), "B".repeat(40));
        let patch = format!(
            "@@ -1,4 +1,4 @@\n -----BEGIN PRIVATE KEY-----\n-{old}\n+{new}\n -----END PRIVATE KEY-----\n tail"
        );
        let scrubbed = scrub_unified_patch_with(&patch, goat2_secret_redaction::redact_text);
        assert!(
            !scrubbed.contains(&old) && !scrubbed.contains(&new),
            "{scrubbed}"
        );
        assert!(scrubbed.ends_with("\n tail"), "{scrubbed}");
        assert_eq!(
            scrubbed.lines().count(),
            patch.lines().count(),
            "{scrubbed}"
        );
    }

    #[test]
    fn diff_paths_are_quoted_as_git_does() {
        assert_eq!(quote_diff_path("a/한글 file.rs"), "a/한글 file.rs");
        assert_eq!(quote_diff_path("a/q\"\\\t\u{1}"), "\"a/q\\\"\\\\\\t\\001\"");
    }
}
