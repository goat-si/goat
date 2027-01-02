pub(super) const DEFAULT_MAX: &str = "80%";
pub(super) const DEFAULT_HIGH: &str = "70%";
pub(super) const UNIT_PREFIX: &str = "goat2-agent-";
/// Scopes of single commands an agent session runs through the host ([super::MemoryLimit::ToolOf]).
pub(super) const TOOL_PREFIX: &str = "goat2-tool-";
/// The largest default budget of one command: this share of physical RAM (units of 0.01 %).
const DEFAULT_TOOL_SHARE: u32 = 6000;
const DEFAULT_TOOL_MAX: &str = "60%";
/// The smallest byte budget accepted: below it an agent is OOM-killed or throttled at start.
pub(super) const MIN_BYTES: u64 = 64 << 20;

/// A systemd memory size: bytes, or a share of physical RAM in units of 0.01 %.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Size {
    Bytes(u64),
    Permyriad(u32),
}

impl Size {
    /// `<n>` with an optional K, M, G or T (powers of 1024, as systemd reads them), or
    /// `<n>%` from 1 to 100.
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let bad = || format!("not a memory size: {text:?} (use e.g. 80% or 16G)");
        if let Some(percent) = text.strip_suffix('%') {
            let value: u32 = digits(percent).ok_or_else(bad)?;
            return if (1..=100).contains(&value) {
                Ok(Self::Permyriad(value * 100))
            } else {
                Err(bad())
            };
        }
        let (number, shift) = match text.chars().last().map(|c| c.to_ascii_uppercase()) {
            Some('K') => (&text[..text.len() - 1], 10),
            Some('M') => (&text[..text.len() - 1], 20),
            Some('G') => (&text[..text.len() - 1], 30),
            Some('T') => (&text[..text.len() - 1], 40),
            _ => (text, 0),
        };
        let value: u64 = digits(number).ok_or_else(bad)?;
        let bytes = value.checked_mul(1u64 << shift).ok_or_else(bad)?;
        if bytes == 0 {
            return Err(bad());
        }
        Ok(Self::Bytes(bytes))
    }

    /// [Self::parse] for a setting: a byte size must be at least [MIN_BYTES].
    fn parse_budget(text: &str) -> Result<Self, String> {
        match Self::parse(text)? {
            Self::Bytes(bytes) if bytes < MIN_BYTES => Err(format!(
                "{:?} is below the 64M a process needs to start (use e.g. 80% or 16G)",
                text.trim()
            )),
            size => Ok(size),
        }
    }

    /// The `StartTransientUnit` property for `name` (`MemoryMax`, `MemoryHigh`): `t` bytes, or the
    /// `...Scale` form systemd uses for percentages (`u32::MAX` is 100 %).
    pub(super) fn property(self, name: &str) -> [String; 3] {
        match self {
            Self::Bytes(bytes) => [name.to_owned(), "t".to_owned(), bytes.to_string()],
            Self::Permyriad(permyriad) => {
                let scale = u64::from(permyriad) * u64::from(u32::MAX) / 10_000;
                [format!("{name}Scale"), "u".to_owned(), scale.to_string()]
            }
        }
    }
}

fn digits<T: std::str::FromStr>(text: &str) -> Option<T> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// The limits each agent scope, or each command's scope, gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Config {
    pub(super) max: Size,
    pub(super) max_text: String,
    pub(super) high: Option<(Size, String)>,
}

fn is_off(text: &str) -> bool {
    matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "off" | "none" | "0" | "false" | "no"
    )
}

/// The settings from `GOAT2_AGENT_MEMORY_MAX` and `GOAT2_AGENT_MEMORY_HIGH`. `Ok(None)`: turned off.
/// `Err`: a value that is not a usable size (agents get no limit; the reason says which).
pub(super) fn config(max: Option<&str>, high: Option<&str>) -> Result<Option<Config>, String> {
    let max_set = max.is_some_and(|m| !m.trim().is_empty());
    let max_text = if max_set {
        max.unwrap_or_default().trim()
    } else {
        DEFAULT_MAX
    };
    if is_off(max_text) {
        return Ok(None);
    }
    let max = Size::parse_budget(max_text).map_err(|e| format!("GOAT2_AGENT_MEMORY_MAX: {e}"))?;
    let high_text = match high.map(str::trim).filter(|h| !h.is_empty()) {
        Some(text) if is_off(text) => None,
        Some(text) => Some(text),
        None if max_set => None,
        None => Some(DEFAULT_HIGH),
    };
    let high = match high_text {
        Some(text) => Some((
            Size::parse_budget(text).map_err(|e| format!("GOAT2_AGENT_MEMORY_HIGH: {e}"))?,
            text.to_owned(),
        )),
        None => None,
    };
    Ok(Some(Config {
        max,
        max_text: max_text.to_owned(),
        high,
    }))
}

/// The limits of one command's scope, from `GOAT2_TOOL_MEMORY_MAX` and
/// `GOAT2_TOOL_MEMORY_HIGH`. Unset: the smaller of the agent's maximum and 60% of `physical` RAM, without a
/// throttle. `Ok(None)`: turned off, commands share their agent's scope.
pub(super) fn tool_config(
    max: Option<&str>,
    high: Option<&str>,
    agent: &Config,
    physical: Option<u64>,
) -> Result<Option<Config>, String> {
    let set = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let (max, max_text) = match set(max) {
        Some(text) if is_off(&text) => return Ok(None),
        Some(text) => (
            Size::parse_budget(&text).map_err(|e| format!("GOAT2_TOOL_MEMORY_MAX: {e}"))?,
            text,
        ),
        None => default_tool_max(agent, physical),
    };
    let high = match set(high).filter(|text| !is_off(text)) {
        Some(text) => Some((
            Size::parse_budget(&text).map_err(|e| format!("GOAT2_TOOL_MEMORY_HIGH: {e}"))?,
            text,
        )),
        None => None,
    };
    Ok(Some(Config {
        max,
        max_text,
        high,
    }))
}

fn default_tool_max(agent: &Config, physical: Option<u64>) -> (Size, String) {
    let agent_is_smaller = match (agent.max, physical) {
        (Size::Permyriad(agent), _) => agent <= DEFAULT_TOOL_SHARE,
        (Size::Bytes(agent), Some(total)) => {
            agent <= total / 10_000 * u64::from(DEFAULT_TOOL_SHARE)
        }
        // Not comparable without the RAM size: never more than the agent itself.
        (Size::Bytes(_), None) => true,
    };
    if agent_is_smaller {
        (agent.max, agent.max_text.clone())
    } else {
        (
            Size::Permyriad(DEFAULT_TOOL_SHARE),
            DEFAULT_TOOL_MAX.to_owned(),
        )
    }
}

/// Physical RAM in bytes from `/proc/meminfo`.
pub(super) fn mem_total(meminfo: &str) -> Option<u64> {
    let line = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    kib.checked_mul(1024)
}

/// Scope properties a systemd manager may be too old for. Everything else, the memory limits
/// first, is required.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Features {
    /// `OOMPolicy` on scopes.
    pub(super) oom_policy: bool,
    /// `ManagedOOMPreference` (systemd-oomd).
    pub(super) managed_oom_preference: bool,
}

impl Features {
    pub(super) const ALL: Self = Self {
        oom_policy: true,
        managed_oom_preference: true,
    };

    /// These features without the one `reason` (a refused `StartTransientUnit`) calls unknown. None
    /// when the refusal is about anything else, so trying again would not help.
    pub(super) fn without_refused(self, reason: &str) -> Option<Self> {
        if !reason.contains("unknown property") {
            return None;
        }
        let names = |property: &str| {
            reason
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| word == property)
        };
        let fewer = Self {
            oom_policy: self.oom_policy && !names("OOMPolicy"),
            managed_oom_preference: self.managed_oom_preference && !names("ManagedOOMPreference"),
        };
        (fewer != self).then_some(fewer)
    }
}

/// The cgroup v2 path in `/proc/<pid>/cgroup` (its `0::` line).
pub(super) fn cgroup_path(proc_cgroup: &str) -> Option<&str> {
    proc_cgroup
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .map(str::trim)
        .filter(|path| path.starts_with('/'))
}

/// True when a component of `path` is an agent's or a command's scope: this process runs inside an
/// agent.
pub(super) fn inside_agent_scope(path: &str) -> bool {
    path.split('/').any(|part| scope_ids(part).is_some())
}

/// The `<host pid>-<pid>-<n>` part of an agent's or a command's scope name.
fn scope_ids(unit: &str) -> Option<&str> {
    unit.strip_prefix(UNIT_PREFIX)
        .or_else(|| unit.strip_prefix(TOOL_PREFIX))?
        .strip_suffix(".scope")
}

/// The scope that the host `host` made for the agent `pid`, when `path` lies in it.
pub(super) fn scope_of(path: &str, host: u32, pid: u32) -> Option<&str> {
    let made = format!("{UNIT_PREFIX}{host}-{pid}-");
    path.split('/')
        .find(|part| part.starts_with(&made) && scope_ids(part).is_some())
}

/// The service unit of the user's own manager that this cgroup `path` belongs to
/// (`/user.slice/user-<uid>.slice/user@<uid>.service/<slices>/<unit>.service`). None for anything
/// else: a session, a scope, the system manager or another user's manager.
pub(super) fn own_user_service(path: &str, uid: u32) -> Option<String> {
    let manager = format!("/user.slice/user-{uid}.slice/user@{uid}.service/");
    let rest = path.strip_prefix(&manager)?;
    let mut parts = rest.split('/');
    let unit = parts.next_back()?;
    if !parts.all(|slice| slice.ends_with(".slice")) {
        return None;
    }
    let name = unit.strip_suffix(".service")?;
    let valid = !name.is_empty()
        && unit
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:@\\".contains(&b));
    valid.then(|| unit.to_owned())
}

pub(super) fn unit_name(host_pid: u32, pid: u32, n: u64) -> String {
    format!("{UNIT_PREFIX}{host_pid}-{pid}-{n}.scope")
}

pub(super) fn tool_unit_name(host_pid: u32, pid: u32, n: u64) -> String {
    format!("{TOOL_PREFIX}{host_pid}-{pid}-{n}.scope")
}

/// `busctl call` arguments after the object for `StartTransientUnit`: `pid` in a new scope
/// `unit` with the limits, delegated (so later processes can join), collected when empty, and,
/// when the host is a user service, bound to it and stopped after it. An out-of-memory kill in the
/// scope leaves its other processes running, and systemd-oomd picks other scopes first.
pub(super) fn start_args(
    unit: &str,
    pid: u32,
    config: &Config,
    bound: Option<&str>,
    features: Features,
) -> Vec<String> {
    let mut props = scope_props(pid, config, "GOAT agent memory limit", features);
    if features.managed_oom_preference {
        props.push(prop(&["ManagedOOMPreference", "s", "avoid"]));
    }
    if let Some(service) = bound {
        props.push(prop(&["BindsTo", "as", "1", service]));
        props.push(prop(&["Before", "as", "1", service]));
    }
    transient_unit_args(unit, props)
}

/// [start_args] for one command of the session in the scope `agent`: its own limits, stopped with
/// the agent's scope (without one, with the host service), and never before the host service has
/// stopped. systemd-oomd gets no preference, so it picks commands before agents.
pub(super) fn tool_start_args(
    unit: &str,
    pid: u32,
    config: &Config,
    agent: Option<&str>,
    bound: Option<&str>,
    features: Features,
) -> Vec<String> {
    let mut props = scope_props(pid, config, "GOAT tool memory limit", features);
    if let Some(owner) = agent.or(bound) {
        props.push(prop(&["BindsTo", "as", "1", owner]));
    }
    if let Some(agent) = agent {
        props.push(prop(&["PartOf", "as", "1", agent]));
    }
    if let Some(service) = bound {
        props.push(prop(&["Before", "as", "1", service]));
    }
    transient_unit_args(unit, props)
}

fn prop(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

/// The properties every scope gets.
fn scope_props(
    pid: u32,
    config: &Config,
    description: &str,
    features: Features,
) -> Vec<Vec<String>> {
    let mut props = vec![
        prop(&["PIDs", "au", "1", &pid.to_string()]),
        config.max.property("MemoryMax").to_vec(),
    ];
    if let Some((high, _)) = &config.high {
        props.push(high.property("MemoryHigh").to_vec());
    }
    props.push(prop(&["Delegate", "b", "true"]));
    props.push(prop(&["CollectMode", "s", "inactive-or-failed"]));
    props.push(prop(&["Description", "s", description]));
    // A stop (session end, host gone) sends SIGTERM, then SIGKILL after 5 s.
    props.push(prop(&["TimeoutStopUSec", "t", "5000000"]));
    if features.oom_policy {
        props.push(prop(&["OOMPolicy", "s", "continue"]));
    }
    props
}

fn transient_unit_args(unit: &str, props: Vec<Vec<String>>) -> Vec<String> {
    let mut args = vec![
        "StartTransientUnit".to_owned(),
        "ssa(sv)a(sa(sv))".to_owned(),
        unit.to_owned(),
        "fail".to_owned(),
        props.len().to_string(),
    ];
    args.extend(props.into_iter().flatten());
    args.push("0".to_owned());
    args
}

/// `busctl call` arguments for `AttachProcessesToUnit` (`pids` into `unit`).
pub(super) fn attach_args(unit: &str, pids: &[u32]) -> Vec<String> {
    let mut args = vec![
        "AttachProcessesToUnit".to_owned(),
        "ssau".to_owned(),
        unit.to_owned(),
        String::new(),
        pids.len().to_string(),
    ];
    args.extend(pids.iter().map(u32::to_string));
    args
}

/// `busctl call` arguments that stop `unit` (its processes end with it).
pub(super) fn stop_args(unit: &str) -> Vec<String> {
    ["StopUnit", "ss", unit, "replace"]
        .map(str::to_owned)
        .to_vec()
}

/// `busctl call` arguments that list every agent's and command's scope.
pub(super) fn list_args() -> Vec<String> {
    let agents = format!("{UNIT_PREFIX}*.scope");
    let tools = format!("{TOOL_PREFIX}*.scope");
    ["ListUnitsByPatterns", "asas", "0", "2", &agents, &tools]
        .map(str::to_owned)
        .to_vec()
}

/// Unit names in `busctl --json=short` output of `ListUnitsByPatterns`.
pub(super) fn listed_units(json: &str) -> Vec<String> {
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    value["data"][0]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|unit| unit[0].as_str())
        .filter(|name| scope_ids(name).is_some())
        .map(str::to_owned)
        .collect()
}

/// The host pid in the name of an agent's or a command's scope.
pub(super) fn unit_host_pid(unit: &str) -> Option<u32> {
    scope_ids(unit)?.split('-').next()?.parse().ok()
}

/// True when the state in `/proc/<pid>/stat` says the process ended (a zombie not reaped yet).
pub(super) fn stat_ended(stat: &str) -> bool {
    stat.rfind(')')
        .and_then(|end| stat[end + 1..].split_whitespace().next())
        .is_some_and(|state| matches!(state, "Z" | "X"))
}

/// The start time in `/proc/<pid>/stat` (field 22 of proc(5), the 20th after the name).
pub(super) fn stat_start_time(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// The parent and process group in `/proc/<pid>/stat` (after the parenthesised name: state,
/// ppid, pgrp).
pub(super) fn stat_parent_group(stat: &str) -> Option<(u32, i32)> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace().skip(1);
    let parent = fields.next()?.parse().ok()?;
    let group = fields.next()?.parse().ok()?;
    Some((parent, group))
}

/// The processes `root` started (its descendants) and the rest of its process group, without
/// `root`, from (pid, parent, process group) rows.
pub(super) fn descendants(root: u32, processes: &[(u32, u32, i32)]) -> Vec<u32> {
    let mut found: Vec<u32> = Vec::new();
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        for &(pid, ppid, _) in processes {
            if ppid == parent && pid != root && !found.contains(&pid) {
                found.push(pid);
                frontier.push(pid);
            }
        }
    }
    for &(pid, _, group) in processes {
        if i64::from(group) == i64::from(root) && pid != root && !found.contains(&pid) {
            found.push(pid);
        }
    }
    found.sort_unstable();
    found
}

/// Which of the `members` of the scope of `agent` left its process tree: no live parent leads from
/// them to the agent or to the host `host` that started it, and they are not in the agent's process
/// group, which every stop ends. From (pid, parent, process group) rows.
pub(super) fn detached(
    agent: u32,
    host: u32,
    members: &[u32],
    processes: &[(u32, u32, i32)],
) -> Vec<u32> {
    let owned = [descendants(agent, processes), descendants(host, processes)].concat();
    let is_owned = |pid: &u32| *pid == agent || *pid == host || owned.contains(pid);
    members
        .iter()
        .copied()
        .filter(|pid| !is_owned(pid))
        .collect()
}

/// The wait before checking again after the `failures`-th answer that may change: 30 s,
/// doubling, at most 30 min.
pub(super) fn backoff(failures: u32) -> std::time::Duration {
    std::time::Duration::from_secs((30u64 << failures.min(6)).min(1800))
}

/// A short, single-line reason from a tool's stderr.
pub(super) fn short_reason(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("no output");
    line.chars().take(200).collect()
}
