//! Single-line skill paths and shared root aliases for prompts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::disk::skill_file;

pub(super) fn env_home_dir() -> Option<PathBuf> {
    goat2_engine_api::home::host_home()
}

fn single_line_path(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Agent tools accept forward slashes. Strip Windows verbatim prefixes before converting
/// separators, and preserve literal backslashes on other systems.
fn prompt_path(raw: &str, windows: bool) -> String {
    let line = single_line_path(raw);
    if !windows {
        return line;
    }
    goat2_engine_api::verbatim::simplify_verbatim(&line)
        .unwrap_or(line)
        .replace('\\', "/")
}

/// Replace a leading home path with `~` and normalize whitespace and separators.
pub fn compress_path_with_home(raw: &str, home_dir: Option<&Path>) -> String {
    compress_path_with_home_on(raw, home_dir, cfg!(windows))
}

pub(super) fn compress_path_with_home_on(
    raw: &str,
    home_dir: Option<&Path>,
    windows: bool,
) -> String {
    let clean = prompt_path(raw, windows);
    let Some(home) = home_dir else {
        return clean;
    };
    let home_str = prompt_path(&home.to_string_lossy(), windows);
    let home_trimmed = home_str.trim_end_matches(['/', '\\']);
    if home_trimmed.is_empty() {
        return clean;
    }
    if clean == home_trimmed {
        return "~".to_owned();
    }
    if let Some(rest) = clean.strip_prefix(home_trimmed)
        && (rest.starts_with('/') || rest.starts_with('\\'))
    {
        return format!("~{rest}");
    }
    clean
}

/// Convenience wrapper over [compress_path_with_home] using the current process `HOME`/`USERPROFILE`.
pub fn compress_path_for_prompt(path: &Path) -> String {
    let home = env_home_dir();
    compress_path_with_home(&path.to_string_lossy(), home.as_deref())
}

/// Shared root aliases and labeled display paths in input order.
pub type CompressedSkillPaths = (Vec<(String, String)>, Vec<(String, String)>);

/// Alias roots shared by multiple files, counting a skill folder's parent as its root.
pub fn compress_skill_file_paths(
    items: &[(&str, &Path)],
    home_dir: Option<&Path>,
) -> CompressedSkillPaths {
    let split_root = |path: &Path| -> (Option<String>, String) {
        let compressed = compress_path_with_home(&path.to_string_lossy(), home_dir);
        let sep = if compressed.contains('/') {
            '/'
        } else if compressed.contains('\\') {
            '\\'
        } else {
            return (None, compressed);
        };
        let parts: Vec<&str> = compressed.split(sep).collect();
        if parts.len() >= 3
            && parts
                .last()
                .is_some_and(|f| f.eq_ignore_ascii_case("SKILL.md"))
        {
            let root = parts[..parts.len() - 2].join(&sep.to_string());
            let rel = parts[parts.len() - 2..].join(&sep.to_string());
            if !root.is_empty() {
                return (Some(root), rel);
            }
        }
        (None, compressed)
    };

    let parsed: Vec<(&str, Option<String>, String)> = items
        .iter()
        .map(|(label, path)| {
            let (root, rel) = split_root(path);
            (*label, root, rel)
        })
        .collect();

    let mut root_counts: HashMap<&str, usize> = HashMap::new();
    for (_, root, _) in &parsed {
        if let Some(r) = root.as_deref() {
            *root_counts.entry(r).or_insert(0) += 1;
        }
    }

    let mut root_aliases: HashMap<String, String> = HashMap::new();
    let mut root_table: Vec<(String, String)> = Vec::new();
    for (_, root, _) in &parsed {
        if let Some(r) = root.as_deref()
            && root_counts.get(r).copied().unwrap_or(0) >= 2
            && !root_aliases.contains_key(r)
        {
            let alias = format!("r{}", root_table.len());
            root_aliases.insert(r.to_owned(), alias.clone());
            root_table.push((alias, r.to_owned()));
        }
    }

    let entries = parsed
        .into_iter()
        .map(|(label, root, rel)| {
            let display = match root.as_deref().and_then(|r| root_aliases.get(r)) {
                Some(alias) => format!("[{alias}]/{rel}"),
                None => match root {
                    Some(r) => format!("{r}/{rel}"),
                    None => rel,
                },
            };
            (label.to_owned(), display)
        })
        .collect();

    (root_table, entries)
}

/// Format the read-in-full notice with shared root aliases.
pub fn compress_skill_paths(
    items: &[(String, Option<PathBuf>)],
    home_dir: Option<&Path>,
) -> String {
    if items.is_empty() {
        return String::new();
    }
    let skill_files: Vec<(usize, PathBuf)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, (_, dir))| dir.as_ref().map(|d| (idx, skill_file(d))))
        .collect();
    let file_refs: Vec<(&str, &Path)> = skill_files
        .iter()
        .map(|(idx, p)| (items[*idx].0.as_str(), p.as_path()))
        .collect();
    let (root_table, compressed_files) = compress_skill_file_paths(&file_refs, home_dir);
    let mut path_by_idx: HashMap<usize, String> = HashMap::new();
    for ((idx, _), (_, display)) in skill_files.into_iter().zip(compressed_files) {
        path_by_idx.insert(idx, display);
    }

    let formatted: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(idx, (name, _))| match path_by_idx.get(&idx) {
            Some(display) => format!("{name} ({display})"),
            None => name.clone(),
        })
        .collect();

    if root_table.is_empty() {
        format!("Read these skills in full: {}", formatted.join(", "))
    } else {
        let roots = root_table
            .iter()
            .map(|(alias, root)| format!("{alias}={root}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "Read these skills in full [{roots}]: {}",
            formatted.join(", ")
        )
    }
}

pub(super) fn read_in_full_paths_notice(items: &[(String, Option<PathBuf>)]) -> String {
    let home = env_home_dir();
    compress_skill_paths(items, home.as_deref())
}
