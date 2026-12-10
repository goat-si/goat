use super::*;

/// Environment variable Claude Code uses to key its on-disk task list (`#49420` parity).
/// Pinning it to the GOAT thread id preserves tasks across `/clear` inside the same thread.
pub const CLAUDE_TASK_LIST_ID_ENV: &str = "CLAUDE_CODE_TASK_LIST_ID";

/// Sanitize a task list identifier the same way Claude Code maps it to `<config_dir>/tasks/<id>`
/// (non-alphanumeric chars other than `_` and `-` become `-`).
pub fn sanitize_task_list_id(list_id: &str) -> String {
    list_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

pub(super) fn explicit_task_list_id(env: &[(String, String)]) -> Option<String> {
    env.iter()
        .rev()
        .find(|(k, _)| k == CLAUDE_TASK_LIST_ID_ENV)
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// Resolve the effective `CLAUDE_CODE_TASK_LIST_ID` for a thread: preserves an explicit non-empty
/// instance override in `env`, otherwise pins to `thread_id` so `/clear` does not reset tasks.
pub fn claude_task_list_id(env: &[(String, String)], thread_id: &str) -> String {
    explicit_task_list_id(env).unwrap_or_else(|| thread_id.to_owned())
}

/// Resolve `<config_dir>/tasks/<sanitized(list_id)>` using `CLAUDE_CONFIG_DIR` (resolved against
/// `cwd` when relative) or `$HOME/.claude`. Returns `None` when `list_id` is empty/whitespace or
/// sanitizes to an unsafe path segment (never returns the shared `<config_dir>/tasks` root).
pub fn claude_task_list_directory(
    env: &[(String, String)],
    cwd: &str,
    list_id: &str,
) -> Option<PathBuf> {
    let trimmed = list_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let sanitized = sanitize_task_list_id(trimmed);
    if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        return None;
    }
    let config_dir = env
        .iter()
        .rev()
        .find(|(k, _)| k == "CLAUDE_CONFIG_DIR")
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .or_else(|| {
            std::env::var("CLAUDE_CONFIG_DIR")
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        })
        .map(|dir| resolve_path(cwd, &dir))
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude")))?;
    Some(config_dir.join("tasks").join(sanitized))
}

/// Sessions started before GOAT pinned `CLAUDE_CODE_TASK_LIST_ID` stored tasks under the native
/// Claude session id. On resume, copy that legacy task directory into the thread-keyed directory
/// once if no explicit override is configured and the target does not already exist. Best-effort:
/// returns `true` if migrated, `false` otherwise (never fails session startup, never follows
/// symlinks on `tasks/`, `source`, `target`, or children, and bounds copied files/bytes).
pub fn adopt_session_task_list(
    env: &[(String, String)],
    cwd: &str,
    thread_id: &str,
    resumed_session_id: &str,
) -> bool {
    if explicit_task_list_id(env).is_some()
        || thread_id.trim().is_empty()
        || resumed_session_id.trim().is_empty()
    {
        return false;
    }
    let Some(target) = claude_task_list_directory(env, cwd, thread_id) else {
        return false;
    };
    let Some(source) = claude_task_list_directory(env, cwd, resumed_session_id) else {
        return false;
    };
    if source == target {
        return false;
    }
    // Refuse if the shared `tasks/` root is a symlink.
    if let Some(tasks_root) = target.parent()
        && let Ok(root_meta) = std::fs::symlink_metadata(tasks_root)
        && (root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir())
    {
        return false;
    }
    // Use `symlink_metadata` so a dangling symlink at `target` is treated as occupied (refused).
    match std::fs::symlink_metadata(&target) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        _ => return false,
    }
    // Require `source` to be a real non-symlink directory.
    let Ok(src_meta) = std::fs::symlink_metadata(&source) else {
        return false;
    };
    if src_meta.file_type().is_symlink() || !src_meta.file_type().is_dir() {
        return false;
    }
    let mut budget = TaskCopyBudget::default();
    if copy_task_dir(&source, &target, 0, &mut budget).is_ok() {
        true
    } else {
        let _ = std::fs::remove_dir_all(&target);
        false
    }
}

#[derive(Default)]
pub(super) struct TaskCopyBudget {
    pub(super) files: usize,
    pub(super) bytes: u64,
}

pub(super) fn copy_task_dir(
    source: &Path,
    target: &Path,
    depth: usize,
    budget: &mut TaskCopyBudget,
) -> std::io::Result<()> {
    const MAX_DEPTH: usize = 4;
    const MAX_FILES: usize = 256;
    const MAX_BYTES: u64 = 16 * 1024 * 1024;
    if depth > MAX_DEPTH {
        return Ok(());
    }
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let src = entry.path();
        let dst = target.join(entry.file_name());
        if file_type.is_dir() {
            copy_task_dir(&src, &dst, depth + 1, budget)?;
        } else if file_type.is_file() {
            budget.files += 1;
            if budget.files > MAX_FILES {
                return Err(std::io::Error::other("task directory exceeds file limit"));
            }
            let len = entry.metadata()?.len();
            budget.bytes = budget.bytes.saturating_add(len);
            if budget.bytes > MAX_BYTES {
                return Err(std::io::Error::other("task directory exceeds byte limit"));
            }
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}
