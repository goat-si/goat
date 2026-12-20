//! Unique peer alias and `hostLabel` projection for `host.status` entries.
use std::collections::HashMap;

use serde_json::{Value, json};

/// Per-peer `(host_label, alias)` computed across all bound Pen members so every peer has a unique
/// routable `hostLabel` even when multiple VMs share an OS hostname (`machine.name`).
pub(crate) struct PeerLabel {
    pub(crate) host_label: String,
    pub(crate) alias: Option<String>,
}

/// Computes `(host_label, alias)` keyed by `device_id` across the current bound Pen members.
///
/// When a peer's Pen alias (`name`) is non-blank and case-insensitively unique among bound members,
/// `host_label` uses that alias (e.g. `"cc-01"`). When two bound members collide on the same alias
/// or an alias is blank, `host_label` falls back to `device_id` so callers can pass `hostLabel` as
/// `host` without hitting `ambiguous_host`.
pub(crate) fn peer_labels_for_members(
    members: &[(String, String, String)],
    local_name: Option<&str>,
) -> HashMap<String, PeerLabel> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    if let Some(local) = local_name.map(str::trim).filter(|s| !s.is_empty()) {
        *counts.entry(local.to_ascii_lowercase()).or_insert(0) += 1;
    }
    for (_, _, name) in members {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            *counts.entry(trimmed.to_ascii_lowercase()).or_insert(0) += 1;
        }
    }
    let mut out = HashMap::with_capacity(members.len());
    for (_, device_id, name) in members {
        let trimmed = name.trim();
        let alias = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        let unique = alias
            .as_deref()
            .is_some_and(|a| counts.get(&a.to_ascii_lowercase()).copied() == Some(1));
        let host_label = match (&alias, unique) {
            (Some(a), true) => a.clone(),
            _ => device_id.clone(),
        };
        out.insert(device_id.clone(), PeerLabel { host_label, alias });
    }
    out
}

/// Attaches additive `hostLabel` (and `alias` when present) to a `host.status` host entry JSON.
pub(crate) fn apply_host_label(entry: &mut Value, host_label: &str, alias: Option<&str>) {
    let Some(obj) = entry.as_object_mut() else {
        return;
    };
    let label = host_label.trim();
    if !label.is_empty() {
        obj.insert("hostLabel".into(), json!(label));
    }
    if let Some(a) = alias.map(str::trim).filter(|a| !a.is_empty()) {
        obj.insert("alias".into(), json!(a));
    }
}

/// Applies the resolved peer label for `device_id` (falling back to `raw_name` or `device_id`).
pub(crate) fn apply_peer_label(
    entry: &mut Value,
    labels: &HashMap<String, PeerLabel>,
    device_id: &str,
    raw_name: &str,
) {
    if let Some(label) = labels.get(device_id) {
        apply_host_label(entry, &label.host_label, label.alias.as_deref());
    } else {
        let trimmed = raw_name.trim();
        let host_label = if trimmed.is_empty() {
            device_id
        } else {
            trimmed
        };
        apply_host_label(entry, host_label, (!trimmed.is_empty()).then_some(trimmed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_aliases_become_host_label_while_collisions_fall_back_to_device_id() {
        let members = vec![
            ("n1".into(), "dev-1".into(), "cc-01".into()),
            ("n2".into(), "dev-2".into(), "cc-02".into()),
            ("n3".into(), "dev-3".into(), "dup".into()),
            ("n4".into(), "dev-4".into(), "DUP".into()),
            ("n5".into(), "dev-5".into(), "  ".into()),
            ("n6".into(), "dev-6".into(), "local-box".into()),
        ];
        let labels = peer_labels_for_members(&members, Some("Local-Box"));
        assert_eq!(labels["dev-1"].host_label, "cc-01");
        assert_eq!(labels["dev-1"].alias.as_deref(), Some("cc-01"));
        assert_eq!(labels["dev-2"].host_label, "cc-02");
        assert_eq!(labels["dev-3"].host_label, "dev-3");
        assert_eq!(labels["dev-3"].alias.as_deref(), Some("dup"));
        assert_eq!(labels["dev-4"].host_label, "dev-4");
        assert_eq!(labels["dev-4"].alias.as_deref(), Some("DUP"));
        assert_eq!(labels["dev-5"].host_label, "dev-5");
        assert_eq!(labels["dev-5"].alias, None);
        assert_eq!(labels["dev-6"].host_label, "dev-6");
        assert_eq!(labels["dev-6"].alias.as_deref(), Some("local-box"));
    }
}
