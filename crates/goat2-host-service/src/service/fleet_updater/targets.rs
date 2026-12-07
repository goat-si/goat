//! Fleet targets: alias keys, deduplication and filters, SSH config hosts and Pen member targets.

use super::*;

/// Collects all normalized identity aliases for a [`FleetTarget`], expanding `pen-<name>` variants
/// so a machine known through both Pen and SSH deduplicates cleanly.
pub(super) fn target_alias_keys(target: &FleetTarget) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let raw_iter = [target.id.as_str(), target.host.as_str()]
        .into_iter()
        .chain(target.aliases.iter().map(String::as_str));
    for raw in raw_iter {
        if let Some(norm) = normalize_alias(raw) {
            if let Some(stripped) = norm.strip_prefix("pen-")
                && !stripped.is_empty()
            {
                keys.insert(stripped.to_owned());
            }
            keys.insert(norm);
        }
    }
    keys
}

pub(super) fn merge_target_into(dst: &mut FleetTarget, src: FleetTarget) {
    if src.is_local && !dst.is_local {
        dst.is_local = true;
    }
    if (dst.platform.trim().is_empty() || dst.platform.eq_ignore_ascii_case("unknown"))
        && !src.platform.trim().is_empty()
        && !src.platform.eq_ignore_ascii_case("unknown")
    {
        dst.platform = src.platform;
    }
    if dst.machine_label.trim().is_empty() && !src.machine_label.trim().is_empty() {
        dst.machine_label = src.machine_label;
    }

    let mut alias_set: BTreeSet<String> = dst.aliases.iter().cloned().collect();
    alias_set.insert(src.id);
    alias_set.insert(src.host);
    for alias in src.aliases {
        if !alias.trim().is_empty() {
            alias_set.insert(alias);
        }
    }
    dst.aliases = alias_set.into_iter().collect();
}

pub(super) fn sort_targets_deterministically(targets: &mut [FleetTarget]) {
    targets.sort_by(|a, b| {
        b.is_local
            .cmp(&a.is_local)
            .then_with(|| {
                a.machine_label
                    .to_ascii_lowercase()
                    .cmp(&b.machine_label.to_ascii_lowercase())
            })
            .then_with(|| a.id.to_ascii_lowercase().cmp(&b.id.to_ascii_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Deduplicates machines across Pen and SSH aliases using [`goat2_host_kit::alias::normalize_alias`]
/// across `id`, `host`, and `aliases`, returning local targets first followed by a deterministic
/// alphabetical ordering.
#[must_use]
pub fn deduplicate_targets(targets: Vec<FleetTarget>) -> Vec<FleetTarget> {
    // Process local targets first so local identity always wins when aliases overlap.
    let mut ordered = targets;
    ordered.sort_by_key(|t| !t.is_local);

    let mut merged: Vec<Option<FleetTarget>> = Vec::with_capacity(ordered.len());
    let mut alias_to_slot: HashMap<String, usize> = HashMap::new();

    for target in ordered {
        let keys = target_alias_keys(&target);
        if keys.is_empty() {
            continue;
        }
        let mut matched_slots: BTreeSet<usize> = BTreeSet::new();
        for key in &keys {
            if let Some(&slot) = alias_to_slot.get(key) {
                matched_slots.insert(slot);
            }
        }

        if let Some(&primary_slot) = matched_slots.first() {
            // Merge any additional transitively-matched slots into `primary_slot`.
            for &extra_slot in matched_slots.iter().skip(1) {
                if let Some(extra_target) = merged[extra_slot].take() {
                    let extra_keys = target_alias_keys(&extra_target);
                    if let Some(primary) = merged[primary_slot].as_mut() {
                        merge_target_into(primary, extra_target);
                    }
                    for key in extra_keys {
                        alias_to_slot.insert(key, primary_slot);
                    }
                }
            }
            if let Some(primary) = merged[primary_slot].as_mut() {
                merge_target_into(primary, target);
            }
            for key in keys {
                alias_to_slot.insert(key, primary_slot);
            }
        } else {
            let slot = merged.len();
            merged.push(Some(target));
            for key in keys {
                alias_to_slot.insert(key, slot);
            }
        }
    }

    let mut result: Vec<FleetTarget> = merged.into_iter().flatten().collect();
    sort_targets_deterministically(&mut result);
    result
}

pub(super) fn filter_targets(
    targets: Vec<FleetTarget>,
    hosts_filter: Option<&[String]>,
) -> Vec<FleetTarget> {
    let Some(filter) = hosts_filter.filter(|f| !f.is_empty()) else {
        return targets;
    };
    let named = named_host_keys(filter);
    let keep = |t: &FleetTarget| target_alias_keys(t).iter().any(|k| named.contains(k));
    targets.into_iter().filter(keep).collect()
}

/// Normalized keys for the hosts a caller named, with `pen-<name>` also matching `<name>`.
pub(super) fn named_host_keys(filter: &[String]) -> HashSet<String> {
    let norms = filter.iter().filter_map(|raw| normalize_alias(raw));
    norms
        .flat_map(|norm| {
            let stripped = norm.strip_prefix("pen-").filter(|s| !s.is_empty());
            let stripped = stripped.map(str::to_owned);
            stripped.into_iter().chain([norm])
        })
        .collect()
}

// ============================================================================
// Live host-backed implementation (`LiveFleetBackend`)
// ============================================================================

/// Validates an SSH host alias before passing it to `ssh`.
///
/// Rejects empty strings, leading `-` (SSH option injection), wildcards, whitespace, and shell
/// metacharacters.
#[must_use]
pub fn is_valid_ssh_host_alias(alias: &str) -> bool {
    if alias.is_empty() || alias.len() > 255 || alias.starts_with('-') {
        return false;
    }
    alias
        .bytes()
        .all(|b| matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-' | b':' | b'@' | b'%'))
}

/// Extracts concrete SSH host aliases from `~/.ssh/config` content, skipping wildcard patterns
/// (`*`, `?`, `!`) and any alias failing [`is_valid_ssh_host_alias`].
#[must_use]
pub fn parse_ssh_config_hosts(contents: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw_line in contents.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some((keyword, rest)) = split_ssh_config_directive(line) else {
            continue;
        };
        if !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        for token in rest.split_whitespace() {
            let candidate = token.trim_matches('"');
            if candidate.contains('*') || candidate.contains('?') || candidate.starts_with('!') {
                continue;
            }
            if !is_valid_ssh_host_alias(candidate) {
                continue;
            }
            if let Some(norm) = normalize_alias(candidate)
                && seen.insert(norm)
            {
                out.push(candidate.to_owned());
            }
        }
    }
    out
}

pub(super) fn split_ssh_config_directive(line: &str) -> Option<(&str, &str)> {
    let split_idx = line.find(|c: char| c.is_ascii_whitespace() || c == '=')?;
    let keyword = line[..split_idx].trim();
    let rest = line[split_idx + 1..].trim_start_matches([' ', '\t', '=']);
    if keyword.is_empty() || rest.is_empty() {
        return None;
    }
    Some((keyword, rest))
}

/// One bound Pen 2 member, dialed as `<pen_proto>-<name>` (`<nodeId>` when unnamed): the hosts
/// `goat2-pen ssh-config` writes (pen/internal/state/names.go SSHAlias), never v1 Pen's `pen-<name>`,
/// which stays an alias so callers naming that form still match.
#[must_use]
pub fn pen_member_target(
    pen_proto: &str,
    node_id: &str,
    device_id: &str,
    name: &str,
) -> FleetTarget {
    let name = name.trim();
    let member = if name.is_empty() { node_id } else { name };
    let host = format!("{pen_proto}-{member}");
    let aliases = [
        format!("pen-{node_id}"),
        format!("pen-{member}"),
        format!("{pen_proto}-{node_id}"),
    ];
    let ids = [device_id, node_id, name, &host].map(str::to_owned);
    FleetTarget {
        id: device_id.to_owned(),
        machine_label: if name.is_empty() { device_id } else { name }.to_owned(),
        is_local: false,
        platform: "unknown".to_owned(),
        aliases: ids
            .into_iter()
            .chain(aliases)
            .filter(|a| !a.is_empty())
            .collect(),
        host,
    }
}
