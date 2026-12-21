//! Safe, read-only `~/.ssh/config` `Host` -> `HostName` alias resolver.
//!
//! Parses OpenSSH `Host`, `HostName`, and bounded `Include` directives directly without spawning
//! `ssh -G` so `Match exec` directives in user SSH config can NEVER execute arbitrary commands
//! during background repository identity probing.

use std::net::IpAddr;
use std::path::{Path, PathBuf};

const MAX_INCLUDE_DEPTH: usize = 4;
const MAX_TOTAL_BYTES: usize = 256 * 1024;
const MAX_FILES: usize = 32;
const MAX_ALIAS_LEN: usize = 255;

struct Budget {
    bytes_left: usize,
    files_left: usize,
}

/// Resolves an SSH host alias against the current user's `~/.ssh/config` (ignoring all `Match`
/// blocks). Returns `None` when no `HostName` matches, when the alias is malformed, or when the
/// resolved hostname is an IP literal or unexpanded token.
pub fn resolve_ssh_host_alias(alias: &str) -> Option<String> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)?;
    resolve_ssh_host_alias_in(&home.join(".ssh"), alias)
}

/// Resolves `alias` using `<ssh_dir>/config` (with `Include` strictly confined inside `ssh_dir`).
pub fn resolve_ssh_host_alias_in(ssh_dir: &Path, alias: &str) -> Option<String> {
    let alias = alias.trim();
    if !is_valid_host_token(alias) {
        return None;
    }
    let canonical_dir = std::fs::canonicalize(ssh_dir).ok()?;
    let config_path = canonical_dir.join("config");
    let mut budget = Budget {
        bytes_left: MAX_TOTAL_BYTES,
        files_left: MAX_FILES,
    };
    let resolved = resolve_file(&canonical_dir, &config_path, alias, 0, &mut budget)?;
    let expanded = expand_hostname(&resolved, alias)?;
    let normalized = expanded.to_ascii_lowercase();
    if normalized == alias.to_ascii_lowercase()
        || !is_valid_host_token(&normalized)
        || normalized.parse::<IpAddr>().is_ok()
    {
        return None;
    }
    Some(normalized)
}

fn is_valid_host_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ALIAS_LEN
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn expand_hostname(raw: &str, alias: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    // Expand `%h` (remote host alias) and reject any other unexpanded OpenSSH `%` token.
    let expanded = trimmed.replace("%h", alias).replace("%%", "%");
    if expanded.contains('%') {
        return None;
    }
    Some(expanded)
}

fn resolve_file(
    ssh_dir: &Path,
    path: &Path,
    alias: &str,
    depth: usize,
    budget: &mut Budget,
) -> Option<String> {
    if depth > MAX_INCLUDE_DEPTH || budget.files_left == 0 {
        return None;
    }
    let canonical = std::fs::canonicalize(path).ok()?;
    if !canonical.starts_with(ssh_dir) {
        return None;
    }
    let meta = std::fs::metadata(&canonical).ok()?;
    if !meta.is_file() || meta.len() as usize > budget.bytes_left {
        return None;
    }
    budget.files_left -= 1;
    let content = std::fs::read_to_string(&canonical).ok()?;
    budget.bytes_left = budget.bytes_left.saturating_sub(content.len());

    // OpenSSH config starts in an active implicit global block until the first Host/Match line.
    let mut active = true;
    for raw_line in content.lines() {
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let Some((keyword, rest)) = split_directive(line) else {
            continue;
        };
        if keyword.eq_ignore_ascii_case("host") {
            active = matches_host_patterns(alias, rest);
            continue;
        }
        if keyword.eq_ignore_ascii_case("match") {
            // Never evaluate `Match` (especially `Match exec`): deactivate until next `Host`.
            active = false;
            continue;
        }
        if !active {
            continue;
        }
        if keyword.eq_ignore_ascii_case("include") {
            for pattern in split_args(rest) {
                for candidate in expand_include_paths(ssh_dir, &pattern) {
                    if let Some(found) = resolve_file(ssh_dir, &candidate, alias, depth + 1, budget)
                    {
                        return Some(found);
                    }
                }
            }
            continue;
        }
        if keyword.eq_ignore_ascii_case("hostname") {
            let value = split_args(rest).into_iter().next()?;
            return Some(value);
        }
    }
    None
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn split_directive(line: &str) -> Option<(&str, &str)> {
    let idx = line.find(|c: char| c.is_ascii_whitespace() || c == '=')?;
    let keyword = line[..idx].trim();
    let rest = line[idx..].trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '=');
    (!keyword.is_empty() && !rest.is_empty()).then_some((keyword, rest))
}

fn split_args(rest: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in rest.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_ascii_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

fn matches_host_patterns(alias: &str, patterns: &str) -> bool {
    let alias_lower = alias.to_ascii_lowercase();
    let mut positive = false;
    for token in split_args(patterns) {
        if let Some(neg) = token.strip_prefix('!') {
            if wildcard_match(&neg.to_ascii_lowercase(), &alias_lower) {
                return false;
            }
        } else if wildcard_match(&token.to_ascii_lowercase(), &alias_lower) {
            positive = true;
        }
    }
    positive
}

/// Linear-space wildcard matcher (`*` and `?`) for bounded hostnames (<= 255 bytes).
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    if p.len() > MAX_ALIAS_LEN || t.len() > MAX_ALIAS_LEN {
        return false;
    }
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn expand_include_paths(ssh_dir: &Path, raw: &str) -> Vec<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let full = if let Some(rest) = trimmed.strip_prefix("~/") {
        let Some(home) = ssh_dir.parent() else {
            return Vec::new();
        };
        home.join(rest)
    } else if Path::new(trimmed).is_absolute() {
        PathBuf::from(trimmed)
    } else {
        ssh_dir.join(trimmed)
    };
    let Some(file_pat) = full.file_name().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    if !file_pat.contains('*') && !file_pat.contains('?') {
        return vec![full];
    }
    let Some(parent) = full.parent() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut matched: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name_str = name.to_str()?;
            wildcard_match(file_pat, name_str).then(|| entry.path())
        })
        .collect();
    matched.sort();
    matched
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_exact_wildcard_and_included_hosts_while_ignoring_match_exec() {
        let tmp = tempfile::tempdir().unwrap();
        let ssh = tmp.path().join(".ssh");
        std::fs::create_dir_all(ssh.join("config.d")).unwrap();
        std::fs::write(
            ssh.join("config"),
            r#"
# Comment line
Include config.d/*.conf

Match exec "touch /tmp/should-never-run"
    HostName evil.example.com

Host github-work
    HostName github.com
    User git

Host gh-* !gh-blocked
    HostName github.com

Host ip-only
    HostName 192.168.1.10

Host self-host
    HostName %h
"#,
        )
        .unwrap();
        std::fs::write(
            ssh.join("config.d/work.conf"),
            "Host gitlab-corp\n  HostName gitlab.com\n",
        )
        .unwrap();

        assert_eq!(
            resolve_ssh_host_alias_in(&ssh, "github-work").as_deref(),
            Some("github.com")
        );
        assert_eq!(
            resolve_ssh_host_alias_in(&ssh, "gh-team").as_deref(),
            Some("github.com")
        );
        assert_eq!(resolve_ssh_host_alias_in(&ssh, "gh-blocked"), None);
        assert_eq!(
            resolve_ssh_host_alias_in(&ssh, "gitlab-corp").as_deref(),
            Some("gitlab.com")
        );
        assert_eq!(resolve_ssh_host_alias_in(&ssh, "ip-only"), None);
        assert_eq!(resolve_ssh_host_alias_in(&ssh, "self-host"), None);
        assert_eq!(resolve_ssh_host_alias_in(&ssh, "-oProxyCommand=x"), None);
    }
}
