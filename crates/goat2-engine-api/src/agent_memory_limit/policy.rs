pub(super) const DEFAULT_MAX: &str = "80%";
pub(super) const DEFAULT_HIGH: &str = "70%";
pub(super) const UNIT_PREFIX: &str = "goat2-agent-";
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
                "{:?} is below the 64M an agent needs to start (use e.g. 80% or 16G)",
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

/// The limits each agent scope gets.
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

/// The cgroup v2 path in `/proc/<pid>/cgroup` (its `0::` line).
pub(super) fn cgroup_path(proc_cgroup: &str) -> Option<&str> {
    proc_cgroup
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .map(str::trim)
        .filter(|path| path.starts_with('/'))
}

/// True when a component of `path` is an agent scope: this process runs inside an agent.
pub(super) fn inside_agent_scope(path: &str) -> bool {
    path.split('/')
        .any(|part| part.starts_with(UNIT_PREFIX) && part.ends_with(".scope"))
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

/// `busctl call` arguments after the object for `StartTransientUnit`: `pid` in a new scope
/// `unit` with the limits, delegated (so later processes can join), collected when empty, and,
/// when the host is a user service, bound to it and stopped after it.
pub(super) fn start_args(
    unit: &str,
    pid: u32,
    config: &Config,
    bound: Option<&str>,
) -> Vec<String> {
    let mut props: Vec<Vec<String>> = vec![
        vec!["PIDs".into(), "au".into(), "1".into(), pid.to_string()],
        config.max.property("MemoryMax").to_vec(),
    ];
    if let Some((high, _)) = &config.high {
        props.push(high.property("MemoryHigh").to_vec());
    }
    props.push(vec!["Delegate".into(), "b".into(), "true".into()]);
    props.push(vec![
        "CollectMode".into(),
        "s".into(),
        "inactive-or-failed".into(),
    ]);
    props.push(vec![
        "Description".into(),
        "s".into(),
        "GOAT agent memory limit".into(),
    ]);
    // A stop (session end, host gone) sends SIGTERM, then SIGKILL after 5 s.
    props.push(vec!["TimeoutStopUSec".into(), "t".into(), "5000000".into()]);
    if let Some(service) = bound {
        props.push(vec![
            "BindsTo".into(),
            "as".into(),
            "1".into(),
            service.into(),
        ]);
        props.push(vec![
            "Before".into(),
            "as".into(),
            "1".into(),
            service.into(),
        ]);
    }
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

/// `busctl call` arguments that list every agent scope.
pub(super) fn list_args() -> Vec<String> {
    let pattern = format!("{UNIT_PREFIX}*.scope");
    ["ListUnitsByPatterns", "asas", "0", "1", &pattern]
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
        .filter(|name| name.starts_with(UNIT_PREFIX))
        .map(str::to_owned)
        .collect()
}

/// The host pid in an agent scope's name (`goat2-agent-<host pid>-<pid>-<n>.scope`).
pub(super) fn unit_host_pid(unit: &str) -> Option<u32> {
    let rest = unit.strip_prefix(UNIT_PREFIX)?.strip_suffix(".scope")?;
    rest.split('-').next()?.parse().ok()
}

/// The parent and process group in `/proc/<pid>/stat` (after the parenthesised name: state,
/// ppid, pgrp).
/// The start time in `/proc/<pid>/stat` (field 22 of proc(5), the 20th after the name).
pub(super) fn stat_start_time(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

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
