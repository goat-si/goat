//! Finds each provider's session logs and stores under the configured roots.

use std::collections::HashSet;
use std::path::Path;

use crate::providers::usage_ledger::types::{UsageLedgerConfig, UsageProvider};

use super::{DiscoveredFile, FileFormat};

/// Returns `true` when `root` was cleanly walked or does not exist (`NotFound`),
/// and `false` when `root` failed to read (e.g. transient permission/IO error).
pub(super) fn discover_jsonl_files(
    root: &Path,
    provider: UsageProvider,
    max_depth: usize,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
) -> bool {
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
                let dir_canon = std::fs::canonicalize(&path).unwrap_or(path);
                if visited_dirs.insert(dir_canon.clone()) {
                    stack.push((dir_canon, depth + 1));
                }
            } else if file_type.is_file() && is_jsonl_file(&path) {
                let canon = std::fs::canonicalize(&path).unwrap_or(path);
                let key = canon.to_string_lossy().into_owned();
                if seen_keys.insert(key.clone()) {
                    out.push(DiscoveredFile {
                        key,
                        path: canon,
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

fn discover_antigravity_root(
    root: &Path,
    max_depth: usize,
    allow_jsonl: bool,
    require_conversations_dir_for_db: bool,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
) -> bool {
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
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();

            let classify = |candidate: &Path| -> Option<FileFormat> {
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
                let dir_canon = std::fs::canonicalize(&path).unwrap_or(path);
                if visited_dirs.insert(dir_canon.clone()) {
                    stack.push((dir_canon, depth + 1));
                }
            } else if file_type.is_file() {
                let canon = std::fs::canonicalize(&path).unwrap_or(path);
                if let Some(format) = classify(&canon) {
                    let key = canon.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: canon,
                            provider: UsageProvider::Antigravity,
                            format,
                        });
                    }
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
) -> bool {
    if let Some(explicit) = config.antigravity_logs_dir.as_deref() {
        return discover_antigravity_root(
            explicit,
            config.max_dir_depth,
            true,
            false,
            seen_keys,
            out,
        );
    }

    let mut ok = true;
    // 1. `<home_dir>/.antigravity` (JSONL and `.db` conversation DBs).
    ok &= discover_antigravity_root(
        &config.home_dir.join(".antigravity"),
        config.max_dir_depth,
        true,
        false,
        seen_keys,
        out,
    );
    // 2. `<home_dir>/.gemini/antigravity` (JSONL + `conversations/*.db`).
    ok &= discover_antigravity_root(
        &config.home_dir.join(".gemini").join("antigravity"),
        config.max_dir_depth,
        true,
        true,
        seen_keys,
        out,
    );
    // 3. `<home_dir>/.gemini/antigravity-cli` (JSONL + `conversations/*.db`).
    ok &= discover_antigravity_root(
        &config.home_dir.join(".gemini").join("antigravity-cli"),
        config.max_dir_depth,
        true,
        true,
        seen_keys,
        out,
    );
    // 4. Per-instance ACP profiles under `<data_dir>/providers/antigravity/**/conversations/*.db`.
    if let Some(data_dir) = config.data_dir.as_deref() {
        ok &= discover_antigravity_root(
            &data_dir.join("providers").join("antigravity"),
            config.max_dir_depth,
            false,
            true,
            seen_keys,
            out,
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
) -> bool {
    let root = config.effective_gemini_dir();
    let root_meta = match std::fs::metadata(&root) {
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

    let root_canon = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let skip_antigravity_subdir = config.antigravity_logs_dir.is_none();
    let allow_all_json = config.gemini_logs_dir.is_some();

    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(root_canon.clone());
    let mut stack = vec![(root_canon.clone(), 0usize)];
    let mut root_read_ok = true;

    while let Some((dir, depth)) = stack.pop() {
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
                let dir_canon = std::fs::canonicalize(&path).unwrap_or(path);
                if visited_dirs.insert(dir_canon.clone()) {
                    stack.push((dir_canon, depth + 1));
                }
            } else if file_type.is_file() {
                let canon = std::fs::canonicalize(&path).unwrap_or(path);
                let format = if is_jsonl_file(&canon) {
                    Some(FileFormat::Jsonl)
                } else if is_json_file(&canon)
                    && (allow_all_json || is_gemini_session_json_path(&canon, &root_canon))
                {
                    Some(FileFormat::GeminiJson)
                } else {
                    None
                };
                if let Some(format) = format {
                    let key = canon.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: canon,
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
) -> bool {
    let root = config.effective_opencode_dir();
    let root_meta = match std::fs::metadata(&root) {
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

    let root_canon = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let mut root_ok = true;

    // 1. SQLite databases matching `opencode*.db` directly in `<opencode_dir>`.
    match std::fs::read_dir(&root_canon) {
        Ok(rd) => {
            let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
            entries.sort_by_key(std::fs::DirEntry::file_name);
            for entry in entries {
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
                    let canon = std::fs::canonicalize(&path).unwrap_or(path);
                    let key = canon.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: canon,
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
                            let dir_canon = std::fs::canonicalize(&path).unwrap_or(path);
                            if visited_dirs.insert(dir_canon.clone()) {
                                stack.push((dir_canon, depth + 1));
                            }
                        } else if file_type.is_file() && is_json_file(&path) {
                            let canon = std::fs::canonicalize(&path).unwrap_or(path);
                            let key = canon.to_string_lossy().into_owned();
                            if seen_keys.insert(key.clone()) {
                                out.push(DiscoveredFile {
                                    key,
                                    path: canon,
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
) -> bool {
    let root = config.effective_cursor_dir();
    if config.cursor_logs_dir.is_some() {
        let ok = discover_jsonl_files(
            &root,
            UsageProvider::Cursor,
            config.max_dir_depth,
            seen_keys,
            out,
        );
        let acp_ok =
            discover_cursor_acp_store_dbs(&root.join("acp-sessions"), &root, seen_keys, out);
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
                    let canon = std::fs::canonicalize(&path).unwrap_or(path);
                    let key = canon.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: canon,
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
        );
    }

    // Discover `<home>/.cursor/acp-sessions/*/store.db` SQLite databases.
    ok &= discover_cursor_acp_store_dbs(
        &root_canon.join("acp-sessions"),
        &root_canon,
        seen_keys,
        out,
    );

    ok
}

fn discover_cursor_acp_store_dbs(
    acp_dir: &Path,
    boundary_root: &Path,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
) -> bool {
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
