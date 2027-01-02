//! Redacted `changingNodes` diff tracking and bounded `ignore` filtering for `waitStable`.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{WAIT_STABLE_CHROME_ROLES, fold};

/// Maximum total entries permitted across a [`WaitStableIgnore`] filter.
pub const MAX_WAIT_IGNORE_ENTRIES: usize = 32;
/// Maximum character length of a single `waitStable` ignore token.
pub const MAX_WAIT_IGNORE_TOKEN_CHARS: usize = 64;
/// Maximum redacted changing nodes reported on a `waitStable` timeout.
pub const MAX_WAIT_CHANGING_NODES: usize = 8;

/// Optional node exclusions for `waitStable` so known live indicators (timers, tickers, badges)
/// do not prevent stability detection. Never bypasses security, lock, or curtain checks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitStableIgnore {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    #[serde(
        default,
        alias = "labelContains",
        alias = "label_contains",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub labels: Vec<String>,
}

impl WaitStableIgnore {
    pub fn is_empty(&self) -> bool {
        self.roles.is_empty() && self.refs.is_empty() && self.labels.is_empty()
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        let total = self.roles.len() + self.refs.len() + self.labels.len();
        if total > MAX_WAIT_IGNORE_ENTRIES {
            return Err("waitStable ignore allows at most 32 entries");
        }
        let valid_token = |s: &str| {
            let t = s.trim();
            !t.is_empty()
                && t.chars().count() <= MAX_WAIT_IGNORE_TOKEN_CHARS
                && !t.chars().any(char::is_control)
        };
        if !self
            .roles
            .iter()
            .all(|r| valid_token(r) && !crate::cover::norm(r).is_empty())
        {
            return Err("waitStable ignore.roles entries must be 1..=64 printable characters");
        }
        if !self.labels.iter().all(|l| valid_token(l)) {
            return Err("waitStable ignore.labels entries must be 1..=64 printable characters");
        }
        if !self.refs.iter().all(|r| is_valid_element_ref(r.trim())) {
            return Err("waitStable ignore.refs entries must be @e<digits> refs");
        }
        Ok(())
    }

    /// Parses either `{ roles?, refs?, labels? }` or a shorthand string array `["role", "@e3"]`.
    pub fn from_json(value: &Value) -> Result<Self, &'static str> {
        let parsed = match value {
            Value::Null => Self::default(),
            Value::Array(items) => {
                let mut roles = Vec::new();
                let mut refs = Vec::new();
                for item in items {
                    let s = item
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or("waitStable ignore array entries must be nonempty strings")?;
                    if s.starts_with("@e") {
                        refs.push(s.to_owned());
                    } else {
                        roles.push(s.to_owned());
                    }
                }
                Self {
                    roles,
                    refs,
                    labels: Vec::new(),
                }
            }
            Value::Object(map) => {
                for key in map.keys() {
                    if !matches!(
                        key.as_str(),
                        "roles" | "refs" | "labels" | "labelContains" | "label_contains"
                    ) {
                        return Err("waitStable ignore supports only roles, refs, and labels");
                    }
                }
                let read_list = |keys: &[&str]| -> Result<Vec<String>, &'static str> {
                    let mut out = Vec::new();
                    for key in keys {
                        if let Some(val) = map.get(*key) {
                            if val.is_null() {
                                continue;
                            }
                            let arr = val
                                .as_array()
                                .ok_or("waitStable ignore fields must be arrays of strings")?;
                            for entry in arr {
                                let s = entry
                                    .as_str()
                                    .ok_or("waitStable ignore entries must be strings")?;
                                out.push(s.trim().to_owned());
                            }
                        }
                    }
                    Ok(out)
                };
                Self {
                    roles: read_list(&["roles"])?,
                    refs: read_list(&["refs"])?,
                    labels: read_list(&["labels", "labelContains", "label_contains"])?,
                }
            }
            _ => return Err("waitStable ignore must be an array of strings or an object"),
        };
        parsed.validate()?;
        Ok(parsed)
    }
}

/// Rounded integer bounds for a redacted [`WaitStableChangingNode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WaitStableBounds {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

/// Strictly redacted diagnostic summary of a node that kept changing during `waitStable`.
/// Never carries raw screen text, labels, or element values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitStableChangingNode {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_id: Option<String>,
    pub role: String,
    pub bounds: WaitStableBounds,
    pub change_fields: Vec<String>,
    pub change_count: u64,
    pub redacted: bool,
}

pub(super) struct CompiledIgnore {
    roles_norm: Vec<String>,
    refs: BTreeSet<String>,
    labels_folded: Vec<String>,
}

impl CompiledIgnore {
    pub(super) fn compile(ignore: &WaitStableIgnore) -> Self {
        Self {
            roles_norm: ignore.roles.iter().map(|r| crate::cover::norm(r)).collect(),
            refs: ignore.refs.iter().map(|r| r.trim().to_owned()).collect(),
            labels_folded: ignore.labels.iter().map(|l| fold(l.trim())).collect(),
        }
    }

    fn matches(
        &self,
        role: &str,
        ref_id: Option<&str>,
        label: &str,
        text: &str,
        is_secure: bool,
    ) -> bool {
        if !self.refs.is_empty()
            && let Some(r) = ref_id
            && self.refs.contains(r)
        {
            return true;
        }
        if !self.roles_norm.is_empty() {
            let norm_role = crate::cover::norm(role);
            if self.roles_norm.iter().any(|r| r == &norm_role) {
                return true;
            }
        }
        if !self.labels_folded.is_empty() && !is_secure {
            let folded_label = fold(label);
            let folded_text = fold(text);
            if self
                .labels_folded
                .iter()
                .any(|needle| folded_label.contains(needle) || folded_text.contains(needle))
            {
                return true;
            }
        }
        false
    }
}

pub(super) struct StableFrame {
    meta: String,
    nodes: Vec<StableNode>,
    pub(super) fingerprint: Vec<String>,
}

struct StableNode {
    match_key: NodeMatchKey,
    ref_id: Option<String>,
    role: String,
    bounds: WaitStableBounds,
    label_hash: u64,
    text_hash: u64,
    value_hash: u64,
    is_secure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum NodeMatchKey {
    Ref(String),
    RoleSlot(String, usize),
}

#[derive(Default)]
pub(super) struct ChangingNodeTracker {
    pub(super) surface_changed: bool,
    entries: BTreeMap<NodeMatchKey, TrackedChange>,
}

struct TrackedChange {
    ref_id: Option<String>,
    role: String,
    bounds: WaitStableBounds,
    change_fields: BTreeSet<&'static str>,
    change_count: u64,
}

impl ChangingNodeTracker {
    pub(super) fn record_diff(&mut self, prev: &StableFrame, curr: &StableFrame) {
        if prev.meta != curr.meta {
            self.surface_changed = true;
        }
        let prev_map: BTreeMap<&NodeMatchKey, &StableNode> =
            prev.nodes.iter().map(|n| (&n.match_key, n)).collect();
        let curr_map: BTreeMap<&NodeMatchKey, &StableNode> =
            curr.nodes.iter().map(|n| (&n.match_key, n)).collect();

        for (key, c) in &curr_map {
            match prev_map.get(key) {
                None => self.bump(
                    key,
                    c,
                    if c.is_secure {
                        &["redacted"]
                    } else {
                        &["added"]
                    },
                ),
                Some(p) => {
                    let mut fields: Vec<&'static str> = Vec::new();
                    if c.is_secure || p.is_secure {
                        if p.role != c.role || p.bounds != c.bounds {
                            fields.push("redacted");
                        }
                    } else {
                        if p.role != c.role {
                            fields.push("role");
                        }
                        if p.label_hash != c.label_hash {
                            fields.push("label");
                        }
                        if p.text_hash != c.text_hash {
                            fields.push("text");
                        }
                        if p.value_hash != c.value_hash {
                            fields.push("value");
                        }
                        if p.bounds != c.bounds {
                            fields.push("bounds");
                        }
                    }
                    if !fields.is_empty() {
                        self.bump(key, c, &fields);
                    }
                }
            }
        }
        for (key, p) in &prev_map {
            if !curr_map.contains_key(key) {
                self.bump(
                    key,
                    p,
                    if p.is_secure {
                        &["redacted"]
                    } else {
                        &["removed"]
                    },
                );
            }
        }
    }

    fn bump(&mut self, key: &NodeMatchKey, node: &StableNode, fields: &[&'static str]) {
        let entry = self
            .entries
            .entry(key.clone())
            .or_insert_with(|| TrackedChange {
                ref_id: node.ref_id.clone(),
                role: node.role.clone(),
                bounds: node.bounds,
                change_fields: BTreeSet::new(),
                change_count: 0,
            });
        entry.ref_id = node.ref_id.clone();
        entry.role = node.role.clone();
        entry.bounds = node.bounds;
        entry.change_fields.extend(fields.iter().copied());
        entry.change_count = entry.change_count.saturating_add(1);
    }

    pub(super) fn top_nodes(&self, limit: usize) -> Vec<WaitStableChangingNode> {
        let mut ranked: Vec<&TrackedChange> = self.entries.values().collect();
        ranked.sort_by(|a, b| {
            b.change_count
                .cmp(&a.change_count)
                .then_with(|| a.role.cmp(&b.role))
                .then_with(|| a.ref_id.cmp(&b.ref_id))
                .then_with(|| a.bounds.cmp(&b.bounds))
        });
        ranked
            .into_iter()
            .take(limit)
            .map(|entry| WaitStableChangingNode {
                ref_id: entry.ref_id.clone(),
                role: entry.role.clone(),
                bounds: entry.bounds,
                change_fields: entry
                    .change_fields
                    .iter()
                    .map(|f| (*f).to_owned())
                    .collect(),
                change_count: entry.change_count,
                redacted: true,
            })
            .collect()
    }
}

/// Compare app, orientation and content roles, labels, text, non-secure values and rounded bounds.
/// Missing, malformed or chrome-only/fully-ignored trees cannot establish equality, even in
/// consecutive frames.
pub(super) fn extract_stable_frame(detail: &Value, ignore: &CompiledIgnore) -> Option<StableFrame> {
    if detail.get("elementsMalformed").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let items = detail.get("elements")?.as_array()?;
    let fg = detail
        .get("foregroundBundle")
        .and_then(Value::as_str)
        .unwrap_or("");
    let orient = detail
        .get("orientation")
        .and_then(Value::as_str)
        .unwrap_or("");
    let meta = format!("meta|{fg}|{orient}");
    let mut parts = vec![meta.clone()];
    let mut nodes = Vec::new();
    let mut role_slots: BTreeMap<String, usize> = BTreeMap::new();
    let mut ref_counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in items.iter().filter(|item| item.is_object()) {
        if let Some(ref_id) = extract_valid_ref(item) {
            *ref_counts.entry(ref_id).or_insert(0) += 1;
        }
    }
    for item in items.iter().filter(|item| item.is_object()) {
        let raw_role = item.get("role").and_then(Value::as_str).unwrap_or("");
        if WAIT_STABLE_CHROME_ROLES.contains(&raw_role) {
            continue;
        }
        let ref_id = extract_valid_ref(item);
        let label = item.get("label").and_then(Value::as_str).unwrap_or("");
        let text = item.get("text").and_then(Value::as_str).unwrap_or("");
        let secure = item
            .get("isSecure")
            .or_else(|| item.get("is_secure"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || crate::cover::is_secure_role(&crate::cover::norm(raw_role));
        if ignore.matches(raw_role, ref_id.as_deref(), label, text, secure) {
            continue;
        }
        let value = if secure {
            String::new()
        } else {
            item.get("value")
                .filter(|v| !v.is_null())
                .map(Value::to_string)
                .unwrap_or_default()
        };
        let bounds_val = item.get("bounds");
        let q = |key: &str| {
            bounds_val
                .and_then(|b| b.get(key))
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .map(|v| v.round() as i64)
                .unwrap_or(0)
        };
        let bounds = WaitStableBounds {
            x: q("x"),
            y: q("y"),
            width: q("width"),
            height: q("height"),
        };
        parts.push(format!(
            "el|{raw_role}|{label}|{text}|{value}|{}|{}|{}|{}",
            bounds.x, bounds.y, bounds.width, bounds.height
        ));
        let clean_role = sanitize_role_token(raw_role);
        let slot = {
            let counter = role_slots.entry(clean_role.clone()).or_insert(0);
            let current = *counter;
            *counter += 1;
            current
        };
        let match_key = match ref_id.as_ref() {
            Some(r) if ref_counts.get(r).copied() == Some(1) => NodeMatchKey::Ref(r.clone()),
            _ => NodeMatchKey::RoleSlot(clean_role.clone(), slot),
        };
        nodes.push(StableNode {
            match_key,
            ref_id,
            role: clean_role,
            bounds,
            label_hash: if secure { 0 } else { stable_hash(label) },
            text_hash: if secure { 0 } else { stable_hash(text) },
            value_hash: if secure { 0 } else { stable_hash(&value) },
            is_secure: secure,
        });
    }
    (parts.len() > 1).then_some(StableFrame {
        meta,
        nodes,
        fingerprint: parts,
    })
}

fn extract_valid_ref(item: &Value) -> Option<String> {
    item.get("elementRef")
        .and_then(|r| r.get("refId"))
        .or_else(|| item.get("refId"))
        .or_else(|| item.get("ref"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|r| is_valid_element_ref(r))
        .map(str::to_owned)
}

fn is_valid_element_ref(raw: &str) -> bool {
    raw.strip_prefix("@e").is_some_and(|digits| {
        (1..=12).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

fn sanitize_role_token(raw: &str) -> String {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(MAX_WAIT_IGNORE_TOKEN_CHARS)
        .collect();
    if clean.is_empty() {
        "unknown".to_owned()
    } else {
        clean
    }
}

fn stable_hash(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::{Value, json};

    use super::*;
    use crate::wait::wait_until_stable_filtered;
    use crate::{ActionEffect, CommandReceipt, CommandVerdict, PrivacyCurtainGate, SnapshotId};

    fn clear_frame(elements: Value) -> CommandReceipt {
        CommandReceipt {
            verdict: CommandVerdict::Confirmed,
            effect: ActionEffect::Done,
            snapshot_id: Some(SnapshotId::new("snap-s1").unwrap()),
            error_code: None,
            nothing_sent: false,
            detail: json!({
                "method": "phone.observe",
                "foregroundBundle": "com.example.app",
                "orientation": "portrait",
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "elements": elements,
            }),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_reports_redacted_changing_nodes_without_leaking_screen_text() {
        let gate = Arc::new(PrivacyCurtainGate::new());
        let calls = AtomicUsize::new(0);
        let out = wait_until_stable_filtered(
            "phone.waitStable",
            200,
            1_000,
            &WaitStableIgnore::default(),
            || {
                let n = calls.fetch_add(1, Ordering::SeqCst);
                let r = clear_frame(json!([
                    { "elementRef": { "refId": "@e1" }, "role": "static_text", "label": "Settings", "bounds": { "x": 10, "y": 10, "width": 100, "height": 30 } },
                    { "elementRef": { "refId": "@e2" }, "role": "timer_text", "label": format!("PrivateAccount #987654 tick {n}"), "text": format!("SecretBalance ${n}00"), "bounds": { "x": 20, "y": 80, "width": 160, "height": 30 } },
                    { "elementRef": { "refId": "@e3" }, "role": "secure_text_field", "label": "MasterPassphrase", "isSecure": true, "value": format!("hunter{n}"), "bounds": { "x": 20, "y": 140 + (n as i64 % 2) * 4, "width": 200, "height": 40 } }
                ]));
                async move { r }
            },
            || gate.snapshot("d1"),
        )
        .await;
        assert_eq!(out.error_code.as_deref(), Some("wait_timeout"), "{out:?}");
        let serialized = out.detail.to_string();
        for forbidden in [
            "PrivateAccount",
            "987654",
            "SecretBalance",
            "MasterPassphrase",
            "hunter",
        ] {
            assert!(!serialized.contains(forbidden), "{forbidden}: {serialized}");
        }
        let nodes = out.detail["changingNodes"]
            .as_array()
            .expect("changingNodes");
        let timer = nodes
            .iter()
            .find(|n| n["refId"] == "@e2")
            .expect("timer node");
        assert_eq!(
            (&timer["role"], &timer["redacted"]),
            (&json!("timer_text"), &json!(true))
        );
        let fields: Vec<&str> = timer["changeFields"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(fields.contains(&"label") && fields.contains(&"text"));
        let sec = nodes
            .iter()
            .find(|n| n["refId"] == "@e3")
            .expect("secure node");
        assert_eq!(sec["changeFields"], json!(["redacted"]));
    }

    #[tokio::test(start_paused = true)]
    async fn ignore_filter_settles_past_live_indicators_and_never_settles_empty_tree() {
        let make_frame = |n: usize| {
            clear_frame(json!([
                { "elementRef": { "refId": "@e1" }, "role": "static_text", "label": "Inbox", "bounds": { "x": 10, "y": 10, "width": 100, "height": 30 } },
                { "elementRef": { "refId": "@e2" }, "role": "timer_badge", "label": format!("Elapsed 00:{n:02}"), "bounds": { "x": 300, "y": 10, "width": 60, "height": 30 } }
            ]))
        };
        for (name, ignore) in [
            (
                "by_role",
                WaitStableIgnore {
                    roles: vec!["timer_badge".into()],
                    ..Default::default()
                },
            ),
            (
                "by_ref",
                WaitStableIgnore {
                    refs: vec!["@e2".into()],
                    ..Default::default()
                },
            ),
            (
                "by_label",
                WaitStableIgnore {
                    labels: vec!["elapsed 00:".into()],
                    ..Default::default()
                },
            ),
            (
                "shorthand",
                WaitStableIgnore::from_json(&json!(["@e2"])).unwrap(),
            ),
        ] {
            let gate = Arc::new(PrivacyCurtainGate::new());
            let calls = AtomicUsize::new(0);
            let out = wait_until_stable_filtered(
                "phone.waitStable",
                200,
                1_000,
                &ignore,
                || {
                    let r = make_frame(calls.fetch_add(1, Ordering::SeqCst));
                    async move { r }
                },
                || gate.snapshot("d1"),
            )
            .await;
            assert_eq!(out.verdict, CommandVerdict::Confirmed, "{name}: {out:?}");
        }
        let gate = Arc::new(PrivacyCurtainGate::new());
        let ignore_all = WaitStableIgnore {
            refs: vec!["@e1".into(), "@e2".into()],
            ..Default::default()
        };
        let out = wait_until_stable_filtered(
            "phone.waitStable",
            200,
            1_000,
            &ignore_all,
            || {
                let r = make_frame(0);
                async move { r }
            },
            || gate.snapshot("d1"),
        )
        .await;
        assert_eq!(out.error_code.as_deref(), Some("wait_timeout"));
        assert!(out.detail["elementlessPolls"].as_u64().unwrap_or(0) > 0);
    }
}
