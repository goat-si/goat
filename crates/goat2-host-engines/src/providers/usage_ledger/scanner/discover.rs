//! Finds each provider's session logs and stores under the configured roots.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use chrono::{DateTime, Duration, NaiveDate, Utc};

use crate::providers::usage_ledger::types::{UsageLedgerConfig, UsageProvider};

use super::{DiscoveredFile, FileFormat, is_cancelled};

/// Optional directory mtime cache for skipping unchanged historical `YYYY/MM/DD` directories
/// on incremental scans (`full_sweep = false`).
pub(crate) struct DirScanCache<'a> {
    pub(crate) known: &'a HashMap<String, (i64, u32)>,
    pub(crate) next: &'a mut HashMap<String, (i64, u32)>,
    pub(crate) skipped_prefixes: &'a mut Vec<PathBuf>,
    pub(crate) full_sweep: bool,
    pub(crate) today_utc: NaiveDate,
}

fn dir_mtime(path: &Path) -> Option<(i64, u32)> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let dt: DateTime<Utc> = modified.into();
    Some((dt.timestamp(), dt.timestamp_subsec_nanos()))
}

/// True when `dir` ends with a `YYYY/MM/DD` calendar path strictly older than `today_utc - 2 days`.
fn is_historical_dated_dir(dir: &Path, today_utc: NaiveDate) -> bool {
    let Some(day_str) = dir.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some(month_dir) = dir.parent() else {
        return false;
    };
    let Some(month_str) = month_dir.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some(year_dir) = month_dir.parent() else {
        return false;
    };
    let Some(year_str) = year_dir.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if year_str.len() != 4 || month_str.len() != 2 || day_str.len() != 2 {
        return false;
    }
    let (Ok(y), Ok(m), Ok(d)) = (
        year_str.parse::<i32>(),
        month_str.parse::<u32>(),
        day_str.parse::<u32>(),
    ) else {
        return false;
    };
    let Some(date) = NaiveDate::from_ymd_opt(y, m, d) else {
        return false;
    };
    date < today_utc - Duration::days(2)
}

/// Returns `true` when `root` was cleanly walked or does not exist (`NotFound`),
/// and `false` when `root` failed to read (e.g. transient permission/IO error).
pub(super) fn discover_jsonl_files(
    root: &Path,
    provider: UsageProvider,
    max_depth: usize,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
    mut dir_cache: Option<&mut DirScanCache<'_>>,
    cancel: &AtomicBool,
) -> bool {
    if is_cancelled(cancel) {
        return false;
    }
    let root_meta = match std::fs::metadata(root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat usage log root; keeping existing cursors");
            return false;
        }
    };
    if !root_meta.is_dir() {
        return false;
    }

    let root_canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(root_canon.clone());

    let mut stack = vec![(root_canon.clone(), 0usize)];
    let mut root_read_ok = true;
    while let Some((dir, depth)) = stack.pop() {
        if is_cancelled(cancel) {
            return false;
        }
        if depth > 0
            && let Some(cache) = dir_cache.as_deref_mut()
            && is_historical_dated_dir(&dir, cache.today_utc)
            && let Some(mtime) = dir_mtime(&dir)
        {
            let dir_key = dir.to_string_lossy().into_owned();
            cache.next.insert(dir_key.clone(), mtime);
            if !cache.full_sweep && cache.known.get(&dir_key) == Some(&mtime) {
                cache.skipped_prefixes.push(dir);
                continue;
            }
        }
        let read_dir = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(err) => {
                if depth == 0 {
                    tracing::debug!(error = %err, "failed to read usage log root; keeping existing cursors");
                    root_read_ok = false;
                }
                continue;
            }
        };

        let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);

        for entry in entries {
            if is_cancelled(cancel) {
                return false;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();

            if file_type.is_symlink() {
                let Ok(target) = std::fs::canonicalize(&path) else {
                    continue;
                };
                if !target.starts_with(&root_canon) {
                    continue;
                }
                let Ok(target_meta) = std::fs::metadata(&target) else {
                    continue;
                };
                if target_meta.is_dir() {
                    // Skip symlinked directories to prevent cycles and duplicate subtree walks.
                    continue;
                }
                if target_meta.is_file() && is_jsonl_file(&target) {
                    let key = target.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: target,
                            provider,
                            format: FileFormat::Jsonl,
                        });
                    }
                }
            } else if file_type.is_dir() && depth < max_depth {
                // `dir` is already canonical and `entry` is not a symlink, so `path` is canonical.
                if visited_dirs.insert(path.clone()) {
                    stack.push((path, depth + 1));
                }
            } else if file_type.is_file() && is_jsonl_file(&path) {
                let key = path.to_string_lossy().into_owned();
                if seen_keys.insert(key.clone()) {
                    out.push(DiscoveredFile {
                        key,
                        path,
                        provider,
                        format: FileFormat::Jsonl,
                    });
                }
            }
        }
    }
    root_read_ok
}

fn is_jsonl_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
}

fn is_json_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

fn is_db_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("db"))
}

fn is_opencode_db_name(name: &str) -> bool {
    name.starts_with("opencode") && name.ends_with(".db")
}

fn is_in_conversations_dir(path: &Path, root_canon: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root_canon) else {
        return false;
    };
    rel.parent()
        .and_then(|p| p.file_name())
        .is_some_and(|name| name == "conversations")
}

/// Returns `true` when any path component looks like an auth, OAuth, credential, secret, or
/// browser/editor state file/directory. Checked BEFORE `stat`/`open` (and on canonical symlink
/// targets) so the usage ledger never reads internal credential or account stores.
fn is_sensitive_auth_path(path: &Path) -> bool {
    const SENSITIVE_MARKERS: &[&str] = &[
        "auth",
        "oauth",
        "credential",
        "secret",
        "keychain",
        "cookie",
        "passwd",
        "password",
        "login",
        "account",
        "identity",
        "vscdb",
        "globalstorage",
        "localstorage",
        "antigravity_state",
        "jetski_state",
        "conversation_summaries",
    ];
    path.components().any(|comp| {
        let Some(name) = comp.as_os_str().to_str() else {
            return false;
        };
        let lower = name.to_ascii_lowercase();
        SENSITIVE_MARKERS
            .iter()
            .any(|marker| lower.contains(marker))
    })
}

fn is_skipped_antigravity_subdir(name: &std::ffi::OsStr) -> bool {
    matches!(
        name.to_str(),
        Some(
            "brain"
                | "log"
                | "worktrees"
                | "presence"
                | "annotations"
                | "cache"
                | "bin"
                | "lib"
                | "crashes"
                | "sidecar_data"
                | "plugin_data"
                | "mcp"
                | "knowledge"
                | "implicit"
                | "daemon"
                | "updater"
                | "voice_chats"
                | "persistent_terminals"
                | "chapter_titles"
                | "scratch"
                | "builtin"
        )
    )
}

fn discover_antigravity_root(
    root: &Path,
    max_depth: usize,
    allow_jsonl: bool,
    require_conversations_dir_for_db: bool,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
    cancel: &AtomicBool,
) -> bool {
    if is_cancelled(cancel) {
        return false;
    }
    let root_meta = match std::fs::metadata(root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat antigravity root; keeping existing cursors");
            return false;
        }
    };
    if !root_meta.is_dir() {
        return false;
    }

    let root_canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(root_canon.clone());
    let mut stack = vec![(root_canon.clone(), 0usize)];
    let mut root_read_ok = true;

    while let Some((dir, depth)) = stack.pop() {
        if is_cancelled(cancel) {
            return false;
        }
        let read_dir = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(err) => {
                if depth == 0 {
                    tracing::debug!(error = %err, "failed to read antigravity root; keeping existing cursors");
                    root_read_ok = false;
                }
                continue;
            }
        };

        let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);

        for entry in entries {
            if is_cancelled(cancel) {
                return false;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();

            let classify = |candidate: &Path| -> Option<FileFormat> {
                if is_sensitive_auth_path(candidate) {
                    return None;
                }
                if allow_jsonl && is_jsonl_file(candidate) {
                    Some(FileFormat::Jsonl)
                } else if is_db_file(candidate)
                    && (!require_conversations_dir_for_db
                        || is_in_conversations_dir(candidate, &root_canon))
                {
                    Some(FileFormat::AntigravitySqlite)
                } else {
                    None
                }
            };

            if is_sensitive_auth_path(&path) {
                continue;
            }

            if file_type.is_symlink() {
                let Ok(target) = std::fs::canonicalize(&path) else {
                    continue;
                };
                if !target.starts_with(&root_canon) || is_sensitive_auth_path(&target) {
                    continue;
                }
                let Ok(target_meta) = std::fs::metadata(&target) else {
                    continue;
                };
                if target_meta.is_dir() || !target_meta.is_file() {
                    continue;
                }
                if let Some(format) = classify(&target) {
                    let key = target.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: target,
                            provider: UsageProvider::Antigravity,
                            format,
                        });
                    }
                }
            } else if file_type.is_dir() && depth < max_depth {
                if require_conversations_dir_for_db
                    && is_skipped_antigravity_subdir(entry.file_name().as_os_str())
                {
                    continue;
                }
                if visited_dirs.insert(path.clone()) {
                    stack.push((path, depth + 1));
                }
            } else if file_type.is_file()
                && let Some(format) = classify(&path)
            {
                let key = path.to_string_lossy().into_owned();
                if seen_keys.insert(key.clone()) {
                    out.push(DiscoveredFile {
                        key,
                        path,
                        provider: UsageProvider::Antigravity,
                        format,
                    });
                }
            }
        }
    }

    root_read_ok
}

pub(super) fn discover_antigravity_files(
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
    cancel: &AtomicBool,
) -> bool {
    if is_cancelled(cancel) {
        return false;
    }
    if let Some(explicit) = config.antigravity_logs_dir.as_deref() {
        return discover_antigravity_root(
            explicit,
            config.max_dir_depth,
            true,
            false,
            seen_keys,
            out,
            cancel,
        );
    }

    let mut ok = true;
    // 1. `<home_dir>/.antigravity` (JSONL and `conversations/*.db`; auth/credential paths excluded).
    ok &= discover_antigravity_root(
        &config.home_dir.join(".antigravity"),
        config.max_dir_depth,
        true,
        true,
        seen_keys,
        out,
        cancel,
    );
    if is_cancelled(cancel) {
        return false;
    }
    // 2. `<home_dir>/.gemini/antigravity` (JSONL + `conversations/*.db`).
    ok &= discover_antigravity_root(
        &config.home_dir.join(".gemini").join("antigravity"),
        config.max_dir_depth,
        true,
        true,
        seen_keys,
        out,
        cancel,
    );
    if is_cancelled(cancel) {
        return false;
    }
    // 3. `<home_dir>/.gemini/antigravity-cli` (JSONL + `conversations/*.db`).
    ok &= discover_antigravity_root(
        &config.home_dir.join(".gemini").join("antigravity-cli"),
        config.max_dir_depth,
        true,
        true,
        seen_keys,
        out,
        cancel,
    );
    if is_cancelled(cancel) {
        return false;
    }
    // 4. Per-instance ACP profiles under `<data_dir>/providers/antigravity/**/conversations/*.db`.
    if let Some(data_dir) = config.data_dir.as_deref() {
        ok &= discover_antigravity_root(
            &data_dir.join("providers").join("antigravity"),
            config.max_dir_depth,
            false,
            true,
            seen_keys,
            out,
            cancel,
        );
    }
    ok
}

fn is_gemini_session_json_path(path: &Path, root_canon: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root_canon) else {
        return false;
    };
    rel.parent().is_some_and(|parent| {
        parent.components().any(|comp| {
            let name = comp.as_os_str();
            name == "chats" || name == "sessions"
        })
    })
}

pub(super) fn discover_gemini_files(
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
    cancel: &AtomicBool,
) -> bool {
    let mut ok = true;
    for root in config.effective_gemini_dirs() {
        if is_cancelled(cancel) {
            return false;
        }
        ok &= discover_gemini_root(&root, config, seen_keys, out, cancel);
    }
    ok
}

fn discover_gemini_root(
    root: &Path,
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
    cancel: &AtomicBool,
) -> bool {
    if is_cancelled(cancel) {
        return false;
    }
    let root_meta = match std::fs::metadata(root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat gemini usage root; keeping existing cursors");
            return false;
        }
    };
    if !root_meta.is_dir() {
        return false;
    }

    let root_canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let skip_antigravity_subdir = config.antigravity_logs_dir.is_none();
    let allow_all_json = config.gemini_logs_dir.is_some();

    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(root_canon.clone());
    let mut stack = vec![(root_canon.clone(), 0usize)];
    let mut root_read_ok = true;

    while let Some((dir, depth)) = stack.pop() {
        if is_cancelled(cancel) {
            return false;
        }
        let read_dir = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(err) => {
                if depth == 0 {
                    tracing::debug!(error = %err, "failed to read gemini usage root; keeping existing cursors");
                    root_read_ok = false;
                }
                continue;
            }
        };

        let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);

        for entry in entries {
            if is_cancelled(cancel) {
                return false;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();

            if depth == 0
                && skip_antigravity_subdir
                && (entry.file_name() == "antigravity" || entry.file_name() == "antigravity-cli")
            {
                continue;
            }

            if file_type.is_symlink() {
                let Ok(target) = std::fs::canonicalize(&path) else {
                    continue;
                };
                if !target.starts_with(&root_canon) {
                    continue;
                }
                let Ok(target_meta) = std::fs::metadata(&target) else {
                    continue;
                };
                if target_meta.is_dir() || !target_meta.is_file() {
                    continue;
                }
                let format = if is_jsonl_file(&target) {
                    Some(FileFormat::Jsonl)
                } else if is_json_file(&target)
                    && (allow_all_json || is_gemini_session_json_path(&target, &root_canon))
                {
                    Some(FileFormat::GeminiJson)
                } else {
                    None
                };
                if let Some(format) = format {
                    let key = target.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: target,
                            provider: UsageProvider::Gemini,
                            format,
                        });
                    }
                }
            } else if file_type.is_dir() && depth < config.max_dir_depth {
                if visited_dirs.insert(path.clone()) {
                    stack.push((path, depth + 1));
                }
            } else if file_type.is_file() {
                let format = if is_jsonl_file(&path) {
                    Some(FileFormat::Jsonl)
                } else if is_json_file(&path)
                    && (allow_all_json || is_gemini_session_json_path(&path, &root_canon))
                {
                    Some(FileFormat::GeminiJson)
                } else {
                    None
                };
                if let Some(format) = format {
                    let key = path.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path,
                            provider: UsageProvider::Gemini,
                            format,
                        });
                    }
                }
            }
        }
    }

    root_read_ok
}

pub(super) fn discover_opencode_files(
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
    cancel: &AtomicBool,
) -> bool {
    let mut ok = true;
    for root in config.effective_opencode_dirs() {
        if is_cancelled(cancel) {
            return false;
        }
        ok &= discover_opencode_root(&root, config, seen_keys, out, cancel);
    }
    ok
}

fn discover_opencode_root(
    root: &Path,
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
    cancel: &AtomicBool,
) -> bool {
    if is_cancelled(cancel) {
        return false;
    }
    let root_meta = match std::fs::metadata(root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat opencode data dir; keeping existing cursors");
            return false;
        }
    };
    if !root_meta.is_dir() {
        return false;
    }

    let root_canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut root_ok = true;

    // 1. SQLite databases matching `opencode*.db` directly in `<opencode_dir>`.
    match std::fs::read_dir(&root_canon) {
        Ok(rd) => {
            let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
            entries.sort_by_key(std::fs::DirEntry::file_name);
            for entry in entries {
                if is_cancelled(cancel) {
                    return false;
                }
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !is_opencode_db_name(&name) {
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if file_type.is_symlink() {
                    let Ok(target) = std::fs::canonicalize(&path) else {
                        continue;
                    };
                    if !target.starts_with(&root_canon) {
                        continue;
                    }
                    let Ok(target_meta) = std::fs::metadata(&target) else {
                        continue;
                    };
                    if target_meta.is_file() {
                        let key = target.to_string_lossy().into_owned();
                        if seen_keys.insert(key.clone()) {
                            out.push(DiscoveredFile {
                                key,
                                path: target,
                                provider: UsageProvider::OpenCode,
                                format: FileFormat::OpenCodeSqlite,
                            });
                        }
                    }
                } else if file_type.is_file() {
                    let key = path.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path,
                            provider: UsageProvider::OpenCode,
                            format: FileFormat::OpenCodeSqlite,
                        });
                    }
                }
            }
        }
        Err(err) => {
            tracing::debug!(error = %err, "failed to read opencode data dir; keeping existing cursors");
            root_ok = false;
        }
    }

    // 2. Legacy JSON files under `<opencode_dir>/storage/message/**/*.json`.
    let legacy_root = root_canon.join("storage").join("message");
    match std::fs::metadata(&legacy_root) {
        Ok(meta) if meta.is_dir() => {
            let legacy_canon =
                std::fs::canonicalize(&legacy_root).unwrap_or_else(|_| legacy_root.clone());
            if legacy_canon.starts_with(&root_canon) {
                let mut visited_dirs = HashSet::new();
                visited_dirs.insert(legacy_canon.clone());
                let mut stack = vec![(legacy_canon, 0usize)];
                while let Some((dir, depth)) = stack.pop() {
                    if is_cancelled(cancel) {
                        return false;
                    }
                    let read_dir = match std::fs::read_dir(&dir) {
                        Ok(rd) => rd,
                        Err(err) => {
                            if depth == 0 {
                                tracing::debug!(error = %err, "failed to read opencode legacy message dir");
                                root_ok = false;
                            }
                            continue;
                        }
                    };
                    let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
                    entries.sort_by_key(std::fs::DirEntry::file_name);
                    for entry in entries {
                        if is_cancelled(cancel) {
                            return false;
                        }
                        let Ok(file_type) = entry.file_type() else {
                            continue;
                        };
                        let path = entry.path();
                        if file_type.is_symlink() {
                            let Ok(target) = std::fs::canonicalize(&path) else {
                                continue;
                            };
                            if !target.starts_with(&root_canon) {
                                continue;
                            }
                            let Ok(target_meta) = std::fs::metadata(&target) else {
                                continue;
                            };
                            if target_meta.is_file() && is_json_file(&target) {
                                let key = target.to_string_lossy().into_owned();
                                if seen_keys.insert(key.clone()) {
                                    out.push(DiscoveredFile {
                                        key,
                                        path: target,
                                        provider: UsageProvider::OpenCode,
                                        format: FileFormat::OpenCodeJson,
                                    });
                                }
                            }
                        } else if file_type.is_dir() && depth < config.max_dir_depth {
                            if visited_dirs.insert(path.clone()) {
                                stack.push((path, depth + 1));
                            }
                        } else if file_type.is_file() && is_json_file(&path) {
                            let key = path.to_string_lossy().into_owned();
                            if seen_keys.insert(key.clone()) {
                                out.push(DiscoveredFile {
                                    key,
                                    path,
                                    provider: UsageProvider::OpenCode,
                                    format: FileFormat::OpenCodeJson,
                                });
                            }
                        }
                    }
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => {}
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat opencode legacy storage dir");
            root_ok = false;
        }
    }

    root_ok
}

pub(super) fn discover_cursor_files(
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
    cancel: &AtomicBool,
) -> bool {
    if is_cancelled(cancel) {
        return false;
    }
    let root = config.effective_cursor_dir();
    if config.cursor_logs_dir.is_some() {
        let ok = discover_jsonl_files(
            &root,
            UsageProvider::Cursor,
            config.max_dir_depth,
            seen_keys,
            out,
            None,
            cancel,
        );
        if is_cancelled(cancel) {
            return false;
        }
        let acp_ok = discover_cursor_acp_store_dbs(
            &root.join("acp-sessions"),
            &root,
            seen_keys,
            out,
            cancel,
        );
        return ok && acp_ok;
    }

    let root_meta = match std::fs::metadata(&root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat cursor usage root; keeping existing cursors");
            return false;
        }
    };
    if !root_meta.is_dir() {
        return false;
    }

    let root_canon = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let mut ok = true;

    // Scan direct `.jsonl` files in `<home>/.cursor/`.
    match std::fs::read_dir(&root_canon) {
        Ok(rd) => {
            let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
            entries.sort_by_key(std::fs::DirEntry::file_name);
            for entry in entries {
                if is_cancelled(cancel) {
                    return false;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if file_type.is_symlink() {
                    let Ok(target) = std::fs::canonicalize(&path) else {
                        continue;
                    };
                    if !target.starts_with(&root_canon) {
                        continue;
                    }
                    let Ok(target_meta) = std::fs::metadata(&target) else {
                        continue;
                    };
                    if target_meta.is_file() && is_jsonl_file(&target) {
                        let key = target.to_string_lossy().into_owned();
                        if seen_keys.insert(key.clone()) {
                            out.push(DiscoveredFile {
                                key,
                                path: target,
                                provider: UsageProvider::Cursor,
                                format: FileFormat::Jsonl,
                            });
                        }
                    }
                } else if file_type.is_file() && is_jsonl_file(&path) {
                    let key = path.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path,
                            provider: UsageProvider::Cursor,
                            format: FileFormat::Jsonl,
                        });
                    }
                }
            }
        }
        Err(err) => {
            tracing::debug!(error = %err, "failed to read cursor usage root; keeping existing cursors");
            ok = false;
        }
    }

    // Recursively scan `<home>/.cursor/usage` and `<home>/.cursor/sessions` only,
    // avoiding unrelated high-churn directories like `extensions/`.
    for sub in ["usage", "sessions"] {
        if is_cancelled(cancel) {
            return false;
        }
        let sub_path = root_canon.join(sub);
        if let Ok(sub_meta) = std::fs::symlink_metadata(&sub_path)
            && sub_meta.file_type().is_symlink()
        {
            continue;
        }
        ok &= discover_jsonl_files(
            &sub_path,
            UsageProvider::Cursor,
            config.max_dir_depth,
            seen_keys,
            out,
            None,
            cancel,
        );
    }

    if is_cancelled(cancel) {
        return false;
    }
    // Discover `<home>/.cursor/acp-sessions/*/store.db` SQLite databases.
    ok &= discover_cursor_acp_store_dbs(
        &root_canon.join("acp-sessions"),
        &root_canon,
        seen_keys,
        out,
        cancel,
    );

    ok
}

fn discover_cursor_acp_store_dbs(
    acp_dir: &Path,
    boundary_root: &Path,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
    cancel: &AtomicBool,
) -> bool {
    if is_cancelled(cancel) {
        return false;
    }
    let boundary_canon =
        std::fs::canonicalize(boundary_root).unwrap_or_else(|_| boundary_root.to_path_buf());
    match std::fs::symlink_metadata(acp_dir) {
        Ok(meta) if meta.file_type().is_symlink() => return true,
        Ok(meta) if meta.is_dir() => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Ok(_) => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat cursor acp-sessions dir");
            return false;
        }
    }

    let read_dir = match std::fs::read_dir(acp_dir) {
        Ok(rd) => rd,
        Err(err) => {
            tracing::debug!(error = %err, "failed to read cursor acp-sessions dir");
            return false;
        }
    };

    let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        if is_cancelled(cancel) {
            return false;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() || file_type.is_symlink() {
            continue;
        }
        let store_path = entry.path().join("store.db");
        let Ok(store_meta) = std::fs::symlink_metadata(&store_path) else {
            continue;
        };
        if store_meta.file_type().is_symlink() {
            let Ok(target) = std::fs::canonicalize(&store_path) else {
                continue;
            };
            if !target.starts_with(&boundary_canon) {
                continue;
            }
            if std::fs::metadata(&target).is_ok_and(|m| m.is_file()) {
                let key = target.to_string_lossy().into_owned();
                if seen_keys.insert(key.clone()) {
                    out.push(DiscoveredFile {
                        key,
                        path: target,
                        provider: UsageProvider::Cursor,
                        format: FileFormat::CursorSqlite,
                    });
                }
            }
        } else if store_meta.is_file() {
            let canon = std::fs::canonicalize(&store_path).unwrap_or(store_path);
            let key = canon.to_string_lossy().into_owned();
            if seen_keys.insert(key.clone()) {
                out.push(DiscoveredFile {
                    key,
                    path: canon,
                    provider: UsageProvider::Cursor,
                    format: FileFormat::CursorSqlite,
                });
            }
        }
    }

    true
}

/// Discovers Grok JSONL usage logs while skipping large non-usage transcripts (`chat_history.jsonl`,
/// `prompt_history.jsonl`, `rewind_points.jsonl`).
pub(super) fn discover_grok_files(
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
    dir_cache: Option<&mut DirScanCache<'_>>,
    cancel: &AtomicBool,
) -> bool {
    let start_len = out.len();
    let ok = discover_jsonl_files(
        &config.effective_grok_dir(),
        UsageProvider::Grok,
        config.max_dir_depth,
        seen_keys,
        out,
        dir_cache,
        cancel,
    );
    if is_cancelled(cancel) {
        return false;
    }
    let mut write_idx = start_len;
    for read_idx in start_len..out.len() {
        let is_non_usage = out[read_idx]
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| {
                matches!(
                    n,
                    "chat_history.jsonl" | "prompt_history.jsonl" | "rewind_points.jsonl"
                )
            });
        if is_non_usage {
            seen_keys.remove(&out[read_idx].key);
        } else {
            if write_idx != read_idx {
                out.swap(write_idx, read_idx);
            }
            write_idx += 1;
        }
    }
    out.truncate(write_idx);
    ok
}

/// Discovers Muse `session.jsonl` transcripts under `<muse_home>/sessions`.
pub(super) fn discover_muse_files(
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
    dir_cache: Option<&mut DirScanCache<'_>>,
    cancel: &AtomicBool,
) -> bool {
    let start_len = out.len();
    let ok = discover_jsonl_files(
        &config.effective_muse_dir(),
        UsageProvider::Other,
        config.max_dir_depth,
        seen_keys,
        out,
        dir_cache,
        cancel,
    );
    if is_cancelled(cancel) {
        return false;
    }
    let mut write_idx = start_len;
    for read_idx in start_len..out.len() {
        let is_session = out[read_idx]
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "session.jsonl");
        if is_session {
            out[read_idx].format = FileFormat::MuseJsonl;
            if write_idx != read_idx {
                out.swap(write_idx, read_idx);
            }
            write_idx += 1;
        } else {
            seen_keys.remove(&out[read_idx].key);
        }
    }
    out.truncate(write_idx);
    ok
}
