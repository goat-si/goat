//! Linux `systemd --user` unit classification and cleanup planning for GOAT host upgrades
//! and shutdowns.
//!
//! Strictly scopes cleanup to validated `goat2-*` unit names so unrelated user units are never
//! stopped or reset.

/// Maximum length of a systemd unit name accepted for cleanup.
const MAX_UNIT_NAME_LEN: usize = 128;

/// Prefixes of transient GOAT units created by detached updaters or ephemeral lifecycle tasks.
const TRANSIENT_UNIT_PREFIXES: [&str; 3] =
    ["goat2-auto-update-", "goat2-upgrade-", "goat2-transient-"];

/// Parsed row from `systemctl --user list-units --all --no-legend --no-pager --plain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemdUnitEntry {
    pub name: String,
    pub load: String,
    pub active: String,
    pub sub: String,
}

/// Scoped cleanup actions to execute against `systemctl --user`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemdCleanupPlan {
    /// Idle exited transient GOAT units that should be stopped before resetting failed state.
    pub stop_units: Vec<String>,
    /// Failed or cleaned GOAT units whose failed state should be cleared via `reset-failed`.
    pub reset_failed_units: Vec<String>,
}

impl SystemdCleanupPlan {
    pub fn is_empty(&self) -> bool {
        self.stop_units.is_empty() && self.reset_failed_units.is_empty()
    }
}

/// True iff `name` is a strictly validated GOAT systemd unit name (`goat2-*.{service,scope,timer}`).
pub fn is_valid_goat_unit_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_UNIT_NAME_LEN || name.starts_with('-') {
        return false;
    }
    if !name.starts_with("goat2-") {
        return false;
    }
    if !(name.ends_with(".service") || name.ends_with(".scope") || name.ends_with(".timer")) {
        return false;
    }
    if name.contains("..") {
        return false;
    }
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'@' | b':'))
}

/// True iff `name` is a validated transient GOAT unit (`goat2-auto-update-*`, `goat2-upgrade-*`,
/// or `goat2-transient-*`).
pub fn is_goat_transient_unit(name: &str) -> bool {
    is_valid_goat_unit_name(name)
        && TRANSIENT_UNIT_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// Parse `systemctl --user list-units --all --no-legend --no-pager --plain` output into entries.
pub fn parse_list_units_plain(stdout: &str) -> Vec<SystemdUnitEntry> {
    let mut entries = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let (Some(name), Some(load), Some(active), Some(sub)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        entries.push(SystemdUnitEntry {
            name: name.to_owned(),
            load: load.to_owned(),
            active: active.to_owned(),
            sub: sub.to_owned(),
        });
    }
    entries
}

/// Live properties from `systemctl --user show --property=Transient,ActiveState,SubState`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemdUnitProperties {
    pub transient: bool,
    pub active_state: String,
    pub sub_state: String,
}

/// Parse key=value lines from `systemctl --user show --property=Transient,ActiveState,SubState`.
pub fn parse_unit_show_properties(stdout: &str) -> SystemdUnitProperties {
    let mut props = SystemdUnitProperties::default();
    for line in stdout.lines() {
        let Some((key, val)) = line.trim().split_once('=') else {
            continue;
        };
        match key {
            "Transient" => props.transient = val.eq_ignore_ascii_case("yes"),
            "ActiveState" => props.active_state = val.to_owned(),
            "SubState" => props.sub_state = val.to_owned(),
            _ => {}
        }
    }
    props
}

/// True iff systemd confirms the unit is genuinely transient and currently idle/exited (not running).
pub fn is_confirmed_idle_transient(props: &SystemdUnitProperties) -> bool {
    props.transient
        && ((props.active_state == "active" && props.sub_state == "exited")
            || (matches!(props.active_state.as_str(), "inactive" | "deactivating")
                && matches!(props.sub_state.as_str(), "dead" | "exited")))
}

/// Plan `systemd --user` cleanup actions strictly for failed GOAT units and idle/exited transient
/// GOAT units. Never touches running/activating units or non-GOAT user units.
pub fn plan_unit_cleanup(entries: &[SystemdUnitEntry]) -> SystemdCleanupPlan {
    let mut plan = SystemdCleanupPlan::default();
    for entry in entries {
        if !is_valid_goat_unit_name(&entry.name) {
            continue;
        }
        let failed = entry.active == "failed" || entry.sub == "failed";
        let transient = is_goat_transient_unit(&entry.name);
        if failed {
            if !plan.reset_failed_units.contains(&entry.name) {
                plan.reset_failed_units.push(entry.name.clone());
            }
            continue;
        }
        if transient && entry.active == "active" && entry.sub == "exited" {
            if !plan.stop_units.contains(&entry.name) {
                plan.stop_units.push(entry.name.clone());
            }
            if !plan.reset_failed_units.contains(&entry.name) {
                plan.reset_failed_units.push(entry.name.clone());
            }
        } else if transient
            && matches!(entry.active.as_str(), "inactive" | "deactivating")
            && matches!(entry.sub.as_str(), "dead" | "exited")
            && entry.load != "not-found"
            && !plan.reset_failed_units.contains(&entry.name)
        {
            plan.reset_failed_units.push(entry.name.clone());
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_validation_rejects_foreign_and_malformed_names() {
        assert!(is_valid_goat_unit_name("goat2-pen.service"));
        assert!(is_valid_goat_unit_name(
            "goat2-auto-update-1234-999.service"
        ));
        assert!(is_valid_goat_unit_name("goat2-transient-worker.scope"));
        assert!(is_goat_transient_unit("goat2-auto-update-1-2.service"));
        assert!(!is_goat_transient_unit("goat2-pen.service"));
        assert!(!is_valid_goat_unit_name("ssh-agent.service"));
        assert!(!is_valid_goat_unit_name("-goat2-pen.service"));
        assert!(!is_valid_goat_unit_name("goat2-pen/../other.service"));
        assert!(!is_valid_goat_unit_name("goat2-pen.socket"));
    }

    #[test]
    fn cleanup_plan_targets_only_failed_goat_and_idle_transient_units() {
        let output = concat!(
            "goat2-pen.service loaded failed failed GOAT 2 Pen\n",
            "goat2-host.service loaded active running GOAT 2 Host\n",
            "goat2-auto-update-42-1000.service loaded active exited Detached update\n",
            "goat2-auto-update-43-1001.service loaded active running Live update\n",
            "goat2-transient-9.scope loaded inactive dead Old scope\n",
            "unrelated-app.service loaded failed failed Should stay untouched\n",
        );
        let entries = parse_list_units_plain(output);
        let plan = plan_unit_cleanup(&entries);
        assert_eq!(plan.stop_units, vec!["goat2-auto-update-42-1000.service"]);
        assert_eq!(
            plan.reset_failed_units,
            vec![
                "goat2-pen.service",
                "goat2-auto-update-42-1000.service",
                "goat2-transient-9.scope",
            ]
        );
        let idle_transient =
            parse_unit_show_properties("Transient=yes\nActiveState=active\nSubState=exited\n");
        let running_transient =
            parse_unit_show_properties("Transient=yes\nActiveState=active\nSubState=running\n");
        let static_unit =
            parse_unit_show_properties("Transient=no\nActiveState=active\nSubState=exited\n");
        assert!(is_confirmed_idle_transient(&idle_transient));
        assert!(!is_confirmed_idle_transient(&running_transient));
        assert!(!is_confirmed_idle_transient(&static_unit));
    }
}
