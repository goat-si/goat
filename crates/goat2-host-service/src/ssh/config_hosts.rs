//! The SSH hosts a person can pick in Add a machine, and what `ssh -G` resolves for one.
//!
//! Adapted from GOAT 1 `packages/ssh/src/config.ts:14-155, 298-443` @ 916b5ccc1b2: the OpenSSH readconf line split
//! (optional "=", argv_split quoting, "#" only at a token start), recursive globbed `Include` relative to
//! `~/.ssh` with `~` expanded and cycles cut, literal `Host` names only (patterns and negations skipped), then
//! `known_hosts` names no config covers (hashed, pattern and marker lines skipped). Only names leave this module:
//! never a host name, user, port or identity file from the config.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use goat2_contracts::{SshHostEntry, SshHostSource};

/// Include nesting OpenSSH allows (readconf.c READCONF_MAX_DEPTH).
const MAX_INCLUDE_DEPTH: usize = 16;
/// A config or known_hosts file bigger than this is not read (a person's config is a few KiB).
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Hosts listed at most (the picker filters; a huge known_hosts must not flood it).
pub const MAX_LISTED_HOSTS: usize = 2000;

/// The folder GOAT writes its own aliases to (`<alias>.conf` + `<alias>.known_hosts`).
pub const GOAT_HOSTS_DIR: &str = "goat2-hosts";
/// Prefix of every alias GOAT makes for a typed address.
pub const GOAT_ALIAS_PREFIX: &str = "goat2-";

/// One config line split like OpenSSH: the lower-cased keyword and its arguments, or `None` arguments when the
/// quoting is broken (the line is then ignored, as ssh refuses it).
pub(crate) fn split_config_line(line: &str) -> Option<(String, Option<Vec<String>>)> {
    let line = line.trim_end_matches([' ', '\t', '\r', '\x0c']);
    let rest = line.trim_start_matches([' ', '\t', '\r']);
    let end = rest.find([' ', '\t', '\r', '=']).unwrap_or(rest.len());
    let keyword = &rest[..end];
    if keyword.is_empty() || keyword.starts_with('#') {
        return None;
    }
    let mut after = rest[end..].trim_start_matches([' ', '\t', '\r']);
    if let Some(stripped) = after.strip_prefix('=') {
        after = stripped.trim_start_matches([' ', '\t', '\r']);
    }
    let mut args = Vec::new();
    let mut token: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = after.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        if c == '\\' && matches!(next, Some('"' | '\'' | '\\'))
            || (c == '\\' && quote.is_none() && next == Some(' '))
        {
            token
                .get_or_insert_with(String::new)
                .push(next.unwrap_or_default());
            chars.next();
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                token.get_or_insert_with(String::new).push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            token.get_or_insert_with(String::new);
        } else if c == ' ' || c == '\t' {
            if let Some(t) = token.take() {
                args.push(t);
            }
        } else if c == '#' && token.is_none() {
            break;
        } else {
            token.get_or_insert_with(String::new).push(c);
        }
    }
    if quote.is_some() {
        return Some((keyword.to_ascii_lowercase(), None));
    }
    if let Some(t) = token {
        args.push(t);
    }
    Some((keyword.to_ascii_lowercase(), Some(args)))
}

fn expand_home(raw: &str, home: &Path) -> PathBuf {
    if raw == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn has_wildcard(s: &str) -> bool {
    s.contains('*') || s.contains('?')
}

/// fnmatch for one path component: `*` any run, `?` one character.
fn glob_match(pattern: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while n < name.len() {
        if p < pattern.len() && (pattern[p] == b'?' || pattern[p] == name[n]) {
            p += 1;
            n += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            mark = n;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            mark += 1;
            n = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

/// Expands an Include pattern like OpenSSH's glob: wildcards in any component, hidden entries only when the
/// pattern names a dot, results sorted by bytes.
fn expand_include(pattern: &Path) -> Vec<PathBuf> {
    let text = pattern.to_string_lossy();
    if !has_wildcard(&text) {
        return if pattern.is_file() {
            vec![pattern.to_path_buf()]
        } else {
            Vec::new()
        };
    }
    let (Some(parent), Some(base)) = (pattern.parent(), pattern.file_name()) else {
        return Vec::new();
    };
    let dirs = if has_wildcard(&parent.to_string_lossy()) {
        expand_dirs(parent)
    } else {
        vec![parent.to_path_buf()]
    };
    let base = base.to_string_lossy().into_owned();
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') && !base.starts_with('.') {
                continue;
            }
            if glob_match(base.as_bytes(), name.as_bytes()) {
                out.push(dir.join(name.as_ref()));
            }
        }
    }
    out.sort_by(|a, b| {
        a.as_os_str()
            .as_encoded_bytes()
            .cmp(b.as_os_str().as_encoded_bytes())
    });
    out
}

fn expand_dirs(pattern: &Path) -> Vec<PathBuf> {
    expand_include(pattern)
        .into_iter()
        .filter(|p| p.is_dir())
        .collect()
}

fn read_small(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// A name GOAT passes to `ssh` as one argument: no option look-alike, no space, quote or shell character.
pub fn is_listable_alias(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('-')
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'@' | b'[' | b']')
        })
}

fn is_pen_alias(alias: &str) -> bool {
    alias.starts_with("goat2-pen-") || alias.starts_with("goat2-dev-pen-")
}

struct Walk<'a> {
    home: &'a Path,
    goat_dir: PathBuf,
    seen_files: HashSet<PathBuf>,
    hosts: BTreeMap<String, SshHostSource>,
    alias_hostnames: BTreeMap<String, Vec<String>>,
}

impl Walk<'_> {
    fn file(&mut self, path: &Path, depth: usize) {
        if depth > MAX_INCLUDE_DEPTH {
            return;
        }
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if !self.seen_files.insert(key.clone()) {
            return;
        }
        let Some(text) = read_small(path) else { return };
        let from_goat = key
            .parent()
            .is_some_and(|p| std::fs::canonicalize(&self.goat_dir).is_ok_and(|g| g == p));
        let mut current_hosts: Vec<String> = Vec::new();
        for line in text.lines() {
            let Some((keyword, Some(args))) = split_config_line(line) else {
                continue;
            };
            match keyword.as_str() {
                "host" => {
                    current_hosts.clear();
                    for name in args {
                        if name.contains('*')
                            || name.contains('?')
                            || name.starts_with('!')
                            || !is_listable_alias(&name)
                        {
                            continue;
                        }
                        let source = if from_goat && name.starts_with(GOAT_ALIAS_PREFIX) {
                            SshHostSource::Goat
                        } else if is_pen_alias(&name) {
                            SshHostSource::Pen
                        } else {
                            SshHostSource::SshConfig
                        };
                        self.hosts.entry(name.clone()).or_insert(source);
                        current_hosts.push(name.to_ascii_lowercase());
                    }
                }
                "match" => {
                    current_hosts.clear();
                }
                "hostname" => {
                    if let Some(target) = args.first().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                        let normalized = target.trim_end_matches('.').to_ascii_lowercase();
                        for alias in &current_hosts {
                            let list = self.alias_hostnames.entry(alias.clone()).or_default();
                            if !list.contains(&normalized) {
                                list.push(normalized.clone());
                            }
                        }
                    }
                }
                "include" => {
                    for raw in args {
                        let expanded = expand_home(&raw, self.home);
                        let pattern = if expanded.is_absolute() {
                            expanded
                        } else {
                            self.home.join(".ssh").join(expanded)
                        };
                        for included in expand_include(&pattern) {
                            self.file(&included, depth + 1);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// Host names from a known_hosts text: plain names and `[host]:port` (as `host:port`), skipping hashed,
/// pattern, negated and marker (`@cert-authority`, `@revoked`) lines.
pub(crate) fn known_hosts_names(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with('@')
            || line.starts_with('|')
        {
            continue;
        }
        let Some(field) = line.split_whitespace().next() else {
            continue;
        };
        for name in field.split(',') {
            if name.contains('*')
                || name.contains('?')
                || name.starts_with('!')
                || name.starts_with('|')
            {
                continue;
            }
            let entry = match name.strip_prefix('[').and_then(|r| r.split_once("]:")) {
                Some((host, "22")) => host.to_owned(),
                Some((host, port)) if host.contains(':') => format!("[{host}]:{port}"),
                Some((host, port)) => format!("{host}:{port}"),
                None => name.to_owned(),
            };
            if is_listable_alias(&entry) {
                out.push(entry);
            }
        }
    }
    out
}

/// The hosts for Add a machine: `~/.ssh/config` and what it includes, then `~/.ssh/known_hosts` names no
/// config names. Sorted by name, one entry per name, at most [MAX_LISTED_HOSTS].
pub fn list_ssh_hosts(home: &Path) -> Vec<SshHostEntry> {
    let ssh_dir = home.join(".ssh");
    let mut walk = Walk {
        home,
        goat_dir: ssh_dir.join(GOAT_HOSTS_DIR),
        seen_files: HashSet::new(),
        hosts: BTreeMap::new(),
        alias_hostnames: BTreeMap::new(),
    };
    walk.file(&ssh_dir.join("config"), 0);
    if let Some(text) = read_small(&ssh_dir.join("known_hosts")) {
        for name in known_hosts_names(&text) {
            walk.hosts.entry(name).or_insert(SshHostSource::KnownHosts);
        }
    }
    walk.hosts
        .into_iter()
        .take(MAX_LISTED_HOSTS)
        .map(|(alias, source)| SshHostEntry {
            target: alias,
            source,
        })
        .collect()
}

/// Host-internal map from lowercased literal `Host` alias in `~/.ssh/config` (and included files)
/// to its configured `HostName` value(s). Held strictly inside the host process for fleet-member
/// deduplication; never serialized onto `SshHostEntry` or `TailnetPeer`.
pub fn ssh_config_alias_hostnames(home: &Path) -> BTreeMap<String, Vec<String>> {
    let ssh_dir = home.join(".ssh");
    let mut walk = Walk {
        home,
        goat_dir: ssh_dir.join(GOAT_HOSTS_DIR),
        seen_files: HashSet::new(),
        hosts: BTreeMap::new(),
        alias_hostnames: BTreeMap::new(),
    };
    walk.file(&ssh_dir.join("config"), 0);
    walk.alias_hostnames
}

/// What `ssh -G <target>` resolved, the keys GOAT needs only. Held in memory, never printed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedSsh {
    pub hostname: String,
    pub port: u16,
    pub user: String,
    pub host_key_alias: Option<String>,
    pub proxy_jump: Option<String>,
    pub proxy_command: Option<String>,
    pub identity_files: Vec<String>,
    pub identities_only: bool,
    pub user_known_hosts_files: Vec<String>,
    pub global_known_hosts_files: Vec<String>,
    pub strict_host_key_checking: String,
    pub update_host_keys: String,
    pub host_key_algorithms: String,
}

/// Parses `ssh -G` output (`keyword value` per line, keywords lower-case).
pub fn parse_ssh_g(stdout: &str) -> ResolvedSsh {
    let mut r = ResolvedSsh {
        port: 22,
        ..ResolvedSsh::default()
    };
    for line in stdout.lines() {
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        let value = value.trim();
        match key {
            "hostname" => r.hostname = value.to_owned(),
            "port" => r.port = value.parse().unwrap_or(22),
            "user" => r.user = value.to_owned(),
            "hostkeyalias" if value != "none" => r.host_key_alias = Some(value.to_owned()),
            "proxyjump" if value != "none" => r.proxy_jump = Some(value.to_owned()),
            "proxycommand" if value != "none" => r.proxy_command = Some(value.to_owned()),
            "identityfile" => r.identity_files.push(value.to_owned()),
            "identitiesonly" => r.identities_only = value == "yes",
            "userknownhostsfile" => {
                r.user_known_hosts_files = value.split_whitespace().map(str::to_owned).collect()
            }
            "globalknownhostsfile" => {
                r.global_known_hosts_files = value.split_whitespace().map(str::to_owned).collect()
            }
            "stricthostkeychecking" => r.strict_host_key_checking = value.to_owned(),
            "updatehostkeys" => r.update_host_keys = value.to_owned(),
            "hostkeyalgorithms" => r.host_key_algorithms = value.to_owned(),
            _ => {}
        }
    }
    r
}

impl ResolvedSsh {
    /// The name ssh looks the host key up under (known_hosts host field).
    pub fn known_hosts_name(&self) -> String {
        if let Some(alias) = &self.host_key_alias {
            return alias.clone();
        }
        if self.port == 22 {
            self.hostname.clone()
        } else {
            format!("[{}]:{}", self.hostname, self.port)
        }
    }
}

#[cfg(test)]
#[path = "config_hosts_tests.rs"]
mod tests;
