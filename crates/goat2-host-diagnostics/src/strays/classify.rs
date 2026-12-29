//! Which processes are orphaned servers of this user, and which are protected.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use super::{ProcessRow, STRAY_TEMPORARY_HOME_MIN_AGE_MS, StrayReason, serve_base_dir};

/// Determine whether a process row is an orphaned server owned by `self_uid` (not `self_pid`,
/// reparented to PID 1, and serving a different data dir than `self_data_dir`).
pub fn orphaned_server(
    row: &ProcessRow,
    self_pid: u32,
    self_uid: u32,
    self_data_dir: &Path,
) -> Option<String> {
    if row.pid == self_pid || row.uid != self_uid || row.ppid != 1 {
        return None;
    }
    let base_dir = serve_base_dir(&row.command)?;
    if paths_match(&base_dir, self_data_dir) {
        return None;
    }
    Some(base_dir)
}

/// Process-table-aware variant of [`orphaned_server`] that also detects detached/orphaned servers
/// whose parent is not PID 1 (e.g., `systemd --user`, `tini`, `dumb-init`, `supervisord`, or a
/// parent PID missing from the process table) while strictly protecting processes whose launcher is
/// still alive, `self_pid`, its ancestors and descendants, other users' processes, and unrelated
/// processes.
pub fn orphaned_server_in_table(
    row: &ProcessRow,
    rows: &[ProcessRow],
    self_pid: u32,
    self_uid: u32,
    self_data_dir: &Path,
) -> Option<String> {
    let by_pid = index_by_pid(rows);
    let self_ancestors = collect_ancestors(self_pid, &by_pid);
    let self_descendants = collect_descendants(self_pid, rows);
    classify_candidate_in_table(
        row,
        &by_pid,
        &self_ancestors,
        &self_descendants,
        self_pid,
        self_uid,
        self_data_dir,
    )
}

pub(super) fn index_by_pid(rows: &[ProcessRow]) -> HashMap<u32, &ProcessRow> {
    let mut map = HashMap::with_capacity(rows.len());
    for row in rows {
        map.insert(row.pid, row);
    }
    map
}

pub(super) fn collect_ancestors(
    start_pid: u32,
    by_pid: &HashMap<u32, &ProcessRow>,
) -> HashSet<u32> {
    let mut ancestors = HashSet::new();
    let mut current = start_pid;
    for _ in 0..=by_pid.len() {
        let Some(row) = by_pid.get(&current) else {
            break;
        };
        if row.ppid == 0 || row.ppid == current || !ancestors.insert(row.ppid) {
            break;
        }
        current = row.ppid;
    }
    ancestors
}

pub(super) fn collect_descendants(root_pid: u32, rows: &[ProcessRow]) -> HashSet<u32> {
    let mut children_by_ppid: HashMap<u32, Vec<u32>> = HashMap::new();
    for row in rows {
        if row.pid != row.ppid {
            children_by_ppid.entry(row.ppid).or_default().push(row.pid);
        }
    }
    let mut descendants = HashSet::new();
    let mut stack = vec![root_pid];
    while let Some(pid) = stack.pop() {
        if let Some(children) = children_by_ppid.get(&pid) {
            for &child in children {
                if descendants.insert(child) {
                    stack.push(child);
                }
            }
        }
    }
    descendants
}

fn command_executable_basename(command: &str) -> Option<String> {
    let first = command.split_whitespace().next()?;
    let trimmed = first.trim_matches(|c| c == '"' || c == '\'');
    let base = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .trim_start_matches('-')
        .to_ascii_lowercase();
    (!base.is_empty()).then_some(base)
}

fn is_subreaper_process(command: &str) -> bool {
    let Some(base) = command_executable_basename(command) else {
        return false;
    };
    match base.as_str() {
        "systemd" => {
            command.split_whitespace().any(|tok| tok == "--user")
                || command.starts_with("/lib/systemd/systemd")
                || command.starts_with("/usr/lib/systemd/systemd")
        }
        "init" | "upstart" | "tini" | "dumb-init" | "docker-init" | "catatonit" | "launchd"
        | "s6-svscan" | "s6-supervise" | "supervisord" => true,
        _ => false,
    }
}

pub(super) fn classify_candidate_in_table(
    row: &ProcessRow,
    by_pid: &HashMap<u32, &ProcessRow>,
    self_ancestors: &HashSet<u32>,
    self_descendants: &HashSet<u32>,
    self_pid: u32,
    self_uid: u32,
    self_data_dir: &Path,
) -> Option<String> {
    if row.pid == self_pid
        || row.uid != self_uid
        || self_ancestors.contains(&row.pid)
        || self_descendants.contains(&row.pid)
    {
        return None;
    }
    let base_dir = serve_base_dir(&row.command)?;
    if paths_match(&base_dir, self_data_dir) {
        return None;
    }

    // Only orphaned processes qualify: reparented to init (PID 1/0), missing parent in the process
    // table, or reparented to a known user-session / container subreaper (e.g. `systemd --user`).
    // Any server whose launcher is still alive (shell, tmux, test harness, desktop app) is never
    // classified as a stray.
    let detached = if row.ppid == 1 || row.ppid == 0 {
        true
    } else {
        match by_pid.get(&row.ppid) {
            None => true,
            Some(parent) => is_subreaper_process(&parent.command),
        }
    };
    if !detached {
        return None;
    }

    Some(base_dir)
}

fn paths_match(candidate: &str, self_dir: &Path) -> bool {
    let cand_norm = normalize_path_str(candidate);
    let self_norm = normalize_path_str(&self_dir.to_string_lossy());
    if cand_norm == self_norm {
        return true;
    }
    if let (Ok(c_real), Ok(s_real)) = (fs::canonicalize(candidate), fs::canonicalize(self_dir))
        && c_real == s_real
    {
        return true;
    }
    false
}

pub(super) fn normalize_path_str(raw: &str) -> String {
    let mut out = raw.to_owned();
    while out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

/// Classify whether an orphaned server is stray based on its home directory and age.
pub fn stray_reason(home_exists: bool, home_is_temp: bool, age_ms: u64) -> Option<StrayReason> {
    if !home_exists {
        return Some(StrayReason::HomeDeleted);
    }
    if home_is_temp && age_ms >= STRAY_TEMPORARY_HOME_MIN_AGE_MS {
        return Some(StrayReason::TemporaryHome);
    }
    None
}
