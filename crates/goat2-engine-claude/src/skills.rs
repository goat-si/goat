//! Claude Code skill discovery, ported from GOAT v1 `ClaudeSkills.ts`,
//! `ClaudePluginLaunchArgs.ts`, `claudeDiscoveryBudget.ts`, and
//! `SkillFrontmatter.ts` at 916b5ccc1b2. This module does not start Claude.
//!
//! Callers provide the selected process home and environment explicitly. In particular a
//! private provider home must never fall back to the host user's Claude account or skills.
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    User,
    Project,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub path: PathBuf,
    pub scope: Scope,
    pub description: Option<String>,
    pub enabled: bool,
    pub user_invocation_only: bool,
    pub user_invocable: bool,
}
/// Values are the environment of the selected Claude instance, not the host process.
pub struct DiscoveryOptions {
    pub home: PathBuf,
    pub config_dir: PathBuf,
    pub cwd: Option<PathBuf>,
    pub launch_args: Vec<String>,
    pub environment: BTreeMap<String, String>,
    /// OS-managed ClaudeCode directory; None disables managed discovery.
    pub managed_dir: Option<PathBuf>,
    /// Additional managed settings files, in increasing precedence order.
    pub managed_settings: Vec<PathBuf>,
    /// Whether config_dir was explicitly selected (controls the account file location).
    pub private_config: bool,
}
impl DiscoveryOptions {
    pub fn new(home: PathBuf, config_dir: PathBuf) -> Self {
        let managed_dir = if cfg!(target_os = "macos") {
            Some(PathBuf::from("/Library/Application Support/ClaudeCode"))
        } else if cfg!(windows) {
            None
        } else {
            Some(PathBuf::from("/etc/claude-code"))
        };
        Self {
            home,
            config_dir,
            cwd: None,
            launch_args: Vec::new(),
            environment: BTreeMap::new(),
            managed_dir,
            managed_settings: Vec::new(),
            private_config: true,
        }
    }

    /// Resolve Windows managed locations from the selected launch environment, case-insensitively.
    pub fn set_windows_managed_paths(&mut self) {
        let value = |name: &str| {
            self.environment
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim())
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let program_data = value("ProgramData");
        let program_files = value("ProgramFiles");
        self.managed_settings = program_data
            .into_iter()
            .map(|p| p.join("ClaudeCode/managed-settings.json"))
            .collect();
        self.managed_dir = program_files.map(|p| p.join("ClaudeCode"));
    }
}
#[derive(Default)]
struct Budget {
    entries: usize,
    bytes: usize,
}
impl Budget {
    fn new(entries: usize, bytes: usize) -> Self {
        Self { entries, bytes }
    }
    fn entry(&mut self) -> bool {
        if self.entries == 0 {
            false
        } else {
            self.entries -= 1;
            true
        }
    }
    fn list(&mut self, path: &Path, limit: usize) -> Vec<String> {
        let Some(iter) = fs::read_dir(path).ok() else {
            return Vec::new();
        };
        let count = self.entries.min(limit);
        let mut names = Vec::new();
        for entry in iter.take(count) {
            self.entries -= 1;
            if let Ok(entry) = entry {
                if let Some(name) = entry.file_name().to_str() {
                    names.push(name.to_owned());
                }
            }
        }
        names.sort();
        names
    }
    fn read(&mut self, path: &Path, limit: usize) -> Option<String> {
        let max = self.bytes.min(limit);
        if max == 0 {
            return None;
        }
        let meta = fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > max as u64 {
            return None;
        }
        let file = File::open(path).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut data = Vec::new();
        file.take(max as u64 + 1).read_to_end(&mut data).ok()?;
        self.bytes = self.bytes.saturating_sub(data.len());
        if data.len() > max {
            return None;
        }
        String::from_utf8(data).ok()
    }
    fn json(&mut self, path: &Path, limit: usize, lenient: bool) -> Option<Value> {
        let text = self.read(path, limit)?;
        if lenient {
            json5::from_str(&text).ok()
        } else {
            serde_json::from_str(&text).ok()
        }
    }
}
const SETTINGS: usize = 1024 * 1024;
const REGISTRY: usize = 2 * 1024 * 1024;
const MANIFEST: usize = 64 * 1024;
const SKILL: usize = 256 * 1024;
#[derive(Default)]
struct Settings {
    overrides: BTreeMap<String, String>,
    plugins: BTreeMap<String, bool>,
    managed_names: BTreeSet<String>,
    hide_synced: bool,
    inline_dirs: Option<String>,
}
fn key(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase()
}
fn lexical(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => (),
            Component::ParentDir => {
                result.pop();
            }
            c => result.push(c.as_os_str()),
        }
    }
    result
}
fn resolve(base: &Path, path: &Path) -> PathBuf {
    lexical(&if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    })
}
fn expand(home: &Path, s: &str) -> PathBuf {
    if s == "~" {
        home.to_path_buf()
    } else if let Some(rest) = s.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(s)
    }
}
fn repo_root(cwd: &Path) -> Option<PathBuf> {
    let mut current = lexical(cwd);
    loop {
        if current.join(".git").exists() {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
}
fn plugin_repo_root(cwd: &Path) -> Option<PathBuf> {
    let root = repo_root(cwd)?;
    let mut budget = Budget::new(3, 3 * 65536);
    let Some(text) = budget.read(&root.join(".git"), 65536) else {
        return Some(root);
    };
    let Some(gitdir) = text.trim().strip_prefix("gitdir:") else {
        return Some(root);
    };
    let gitdir = resolve(&root, Path::new(gitdir.trim()));
    let (Some(common), Some(back)) = (
        budget.read(&gitdir.join("commondir"), 65536),
        budget.read(&gitdir.join("gitdir"), 65536),
    ) else {
        return Some(root);
    };
    let common = resolve(&gitdir, Path::new(common.trim()));
    let backlink = fs::canonicalize(resolve(&gitdir, Path::new(back.trim()))).ok();
    let root_git = fs::canonicalize(root.join(".git")).ok();
    if gitdir.parent() != Some(common.join("worktrees").as_path())
        || backlink.is_none()
        || backlink != root_git
    {
        return Some(root);
    }
    if common.file_name().is_some_and(|s| s == ".git") {
        Some(common.parent().unwrap_or(&common).to_path_buf())
    } else {
        Some(common)
    }
}
fn read_settings(o: &DiscoveryOptions) -> Settings {
    let mut result = Settings::default();
    let mut paths = vec![(o.config_dir.join("settings.json"), false, false)];
    if let Some(cwd) = &o.cwd {
        paths.push((cwd.join(".claude/settings.json"), false, true));
        paths.push((cwd.join(".claude/settings.local.json"), false, false));
        if let Some(root) = repo_root(cwd) {
            if root != *cwd {
                paths.push((root.join(".claude/settings.local.json"), false, false));
            }
        }
    }
    for p in &o.managed_settings {
        paths.push((p.clone(), true, false));
    }
    if let Some(p) = &o.managed_dir {
        paths.push((p.join("managed-settings.json"), true, false));
    }
    for (path, managed, project_shared) in paths {
        let mut budget = Budget::new(1, SETTINGS);
        let Some(v) = budget.json(&path, SETTINGS, true) else {
            continue;
        };
        // This is a separately decoded schema in v1, independent of skillOverrides.
        if path == o.config_dir.join("settings.json") || managed {
            if let Some(v) = v
                .pointer("/env/CLAUDE_CODE_PLUGIN_DIRS")
                .and_then(Value::as_str)
            {
                result.inline_dirs = Some(v.to_owned());
            }
        }
        if v.get("enabledPlugins").is_some_and(|v| !v.is_object()) {
            continue;
        }
        // Schema rejects the entire file if any override has an invalid value.
        if let Some(map) = v.get("skillOverrides") {
            let valid = map.as_object().is_some_and(|m| {
                m.values().all(|v| {
                    matches!(
                        v.as_str(),
                        Some("on" | "off" | "name-only" | "user-invocable-only")
                    )
                })
            });
            if !valid {
                continue;
            }
            for (name, value) in map.as_object().unwrap() {
                result
                    .overrides
                    .insert(name.clone(), value.as_str().unwrap().to_owned());
            }
        }
        if let Some(map) = v.get("enabledPlugins").and_then(Value::as_object) {
            for (name, value) in map {
                if let Some(enabled) = value.as_bool() {
                    result.plugins.insert(name.clone(), enabled);
                    if managed {
                        if let Some((prefix, _)) = name.split_once('@') {
                            result.managed_names.insert(key(prefix));
                        }
                    }
                } else {
                    result.plugins.remove(name);
                }
            }
        }
        if !project_shared && v.get("syncClaudeAiPlugins").and_then(Value::as_bool) == Some(false) {
            result.hide_synced = true;
        }
        // v1 reads settings env only from user and managed settings, not project files.
    }
    result
}
#[derive(Default)]
struct Frontmatter {
    name: Option<String>,
    description: Option<String>,
    user_only: bool,
    non_invocable: bool,
}
fn boolean(v: Option<&serde_yaml::Value>) -> Option<bool> {
    let v = v?;
    if let Some(b) = v.as_bool() {
        return Some(b);
    }
    if let Some(n) = v.as_i64() {
        return match n {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
    }
    match v.as_str()?.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "y" => Some(true),
        "false" | "no" | "off" | "n" => Some(false),
        _ => None,
    }
}
fn frontmatter(text: &str) -> Result<Frontmatter, ()> {
    let normalized = text.replace("\r\n", "\n");
    let Some(rest) = normalized.strip_prefix("---\n") else {
        return Ok(Frontmatter::default());
    };
    let Some(end) = rest
        .find("\n---\n")
        .or_else(|| rest.strip_suffix("\n---").map(str::len))
    else {
        return Ok(Frontmatter::default());
    };
    let yaml = &rest[..end];
    let parsed: serde_yaml::Value = serde_yaml::from_str(yaml)
        .or_else(|_| {
            // Claude accepts plain values containing ': '; quote only the affected scalars.
            let repaired = yaml
                .lines()
                .map(|line| {
                    let Some((k, v)) = line.split_once(':') else {
                        return line.to_owned();
                    };
                    if k.is_empty()
                        || !k
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                    {
                        return line.to_owned();
                    }
                    let value = v.trim_start();
                    if value.contains(": ")
                        && !value.starts_with([
                            '\'', '"', '[', '{', '|', '>', '&', '*', '!', '#', '%', '@', '`', '-',
                            '?', ':',
                        ])
                    {
                        let (scalar, comment) =
                            value.split_once(" #").map_or((value, ""), |(a, b)| {
                                (a, &value[a.len()..a.len() + 2 + b.len()])
                            });
                        format!("{k}: {}{comment}", serde_json::to_string(scalar).unwrap())
                    } else {
                        line.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            serde_yaml::from_str(&repaired)
        })
        .map_err(|_| ())?;
    let map = parsed.as_mapping().ok_or(())?;
    let get = |s: &str| map.get(serde_yaml::Value::String(s.to_owned()));
    let string = |s: &str| {
        get(s)
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    Ok(Frontmatter {
        name: string("name"),
        description: string("description"),
        user_only: boolean(get("disable-model-invocation")) == Some(true),
        non_invocable: boolean(get("user-invocable")) == Some(false),
    })
}
#[derive(Clone)]
struct Root {
    path: PathBuf,
    scope: Scope,
    prefix: Option<String>,
}
fn declared(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) if a.iter().all(Value::is_string) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}
fn contained(install: &Path, values: &[String], budget: &mut Budget) -> Vec<PathBuf> {
    let Ok(canonical) = fs::canonicalize(install) else {
        return Vec::new();
    };
    values
        .iter()
        .take(32)
        .filter_map(|value| {
            if !budget.entry() {
                return None;
            }
            let path = resolve(install, Path::new(value));
            if !path.starts_with(install) || !fs::canonicalize(&path).ok()?.starts_with(&canonical)
            {
                return None;
            }
            Some(path)
        })
        .collect()
}
fn manifest(install: &Path, budget: &mut Budget) -> Option<Value> {
    budget
        .json(&install.join(".claude-plugin/plugin.json"), MANIFEST, false)
        .filter(|v| {
            v.is_object()
                && v.get("name")
                    .is_none_or(|n| n.as_str().is_some_and(|s| !s.is_empty()))
                && v.get("skills").is_none_or(|s| {
                    s.is_string() || s.as_array().is_some_and(|a| a.iter().all(Value::is_string))
                })
        })
}
fn plugin_roots(
    install: &Path,
    scope: Scope,
    prefix: &str,
    m: Option<&Value>,
    entry: Option<&[String]>,
    budget: &mut Budget,
) -> Vec<Root> {
    let default = install.join("skills");
    if let Some(entry) = entry {
        let dirs = contained(install, entry, budget);
        if !dirs.is_empty() {
            return dirs
                .into_iter()
                .map(|path| Root {
                    path: if path == install {
                        default.clone()
                    } else {
                        path
                    },
                    scope,
                    prefix: Some(prefix.to_owned()),
                })
                .collect();
        }
    }
    let mut dirs = Vec::new();
    if default.exists() {
        dirs.push(default);
    }
    let paths = declared(m.and_then(|v| v.get("skills")));
    if m.and_then(|v| v.get("skills")).is_none()
        && dirs.is_empty()
        && install.join("SKILL.md").exists()
    {
        dirs.push(install.to_owned());
    }
    dirs.extend(contained(install, &paths, budget));
    dirs.into_iter()
        .map(|path| Root {
            path,
            scope,
            prefix: Some(prefix.to_owned()),
        })
        .collect()
}
fn launch_directories(args: &[String], flag: &str, variadic: bool) -> Vec<String> {
    let mut result = Vec::new();
    let mut i = 0;
    let mut collecting = false;
    while i < args.len() {
        let s = &args[i];
        if s == "--" {
            break;
        }
        if let Some(value) = s.strip_prefix(&format!("{flag}=")) {
            result.push(value.to_owned());
            collecting = false;
        } else if s == flag {
            if variadic {
                collecting = true;
            } else if let Some(next) = args.get(i + 1) {
                if !next.starts_with("--") {
                    result.push(next.clone());
                    i += 1;
                }
            }
        } else if s.starts_with('-') {
            collecting = false;
            if !variadic && s == "--append-system-prompt" && args.get(i + 1).is_some() {
                i += 1;
            }
        } else if collecting {
            result.push(s.clone());
        }
        i += 1;
    }
    result
}
fn uuid_valid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn synced_bucket(o: &DiscoveryOptions, budget: &mut Budget) -> Option<String> {
    let account_path = if o.private_config {
        o.config_dir.join(".claude.json")
    } else {
        o.home.join(".claude.json")
    };
    let config = budget.json(&account_path, SETTINGS, false);
    let account = config.as_ref().and_then(|v| v.get("oauthAccount"));
    let organization = o
        .environment
        .get("CLAUDE_CODE_ORGANIZATION_UUID")
        .map(String::as_str)
        .or_else(|| account?.get("organizationUuid")?.as_str())?;
    let id = if account.is_some()
        && !o
            .environment
            .get("CLAUDE_CODE_OAUTH_TOKEN")
            .is_some_and(|s| !s.is_empty())
    {
        account?.get("accountUuid")?.as_str()?
    } else {
        o.environment
            .get("CLAUDE_CODE_ACCOUNT_UUID")
            .map(String::as_str)
            .filter(|s| uuid_valid(s))
            .unwrap_or("unbound")
    };
    if !uuid_valid(organization) || (id != "unbound" && !uuid_valid(id)) {
        return None;
    }
    Some(format!(
        "{}_{}",
        organization.to_lowercase(),
        id.to_lowercase()
    ))
}
fn plugin_discovery(o: &DiscoveryOptions, settings: &Settings, budget: &mut Budget) -> Vec<Root> {
    let base = o.cwd.as_deref().unwrap_or(&o.home);
    let mut roots = Vec::new();
    let mut names = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut dirs: Vec<PathBuf> = launch_directories(&o.launch_args, "--plugin-dir", false)
        .into_iter()
        .filter(|s| !s.is_empty() && (o.cwd.is_some() || Path::new(s).is_absolute()))
        .map(|s| resolve(base, Path::new(&s)))
        .collect();
    let configured = settings
        .inline_dirs
        .as_deref()
        .or_else(|| {
            o.environment
                .get("CLAUDE_CODE_PLUGIN_DIRS")
                .map(String::as_str)
        })
        .unwrap_or("");
    let separator = if cfg!(windows) { ';' } else { ':' };
    dirs.extend(
        configured
            .split(separator)
            .take(64)
            .map(|s| expand(&o.home, s.trim()))
            .filter(|p| p.is_absolute())
            .map(|p| lexical(&p)),
    );
    for dir in dirs.into_iter().take(64) {
        if budget.entries == 0 || budget.bytes == 0 || seen.len() >= 128 {
            break;
        }
        budget.entry();
        let candidates = if dir.join(".claude-plugin/plugin.json").exists()
            || dir.join("skills").exists()
            || dir.join("SKILL.md").exists()
        {
            vec![dir]
        } else {
            budget
                .list(&dir, 128)
                .into_iter()
                .map(|name| dir.join(name))
                .filter(|p| p.join(".claude-plugin/plugin.json").exists())
                .collect()
        };
        for install in candidates {
            if seen.len() >= 128 || budget.bytes == 0 {
                break;
            }
            if !seen.insert(install.clone()) {
                continue;
            }
            let m = manifest(&install, budget);
            if m.is_none() && install.join(".claude-plugin/plugin.json").exists() {
                continue;
            }
            let prefix = m
                .as_ref()
                .and_then(|v| v.get("name"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| install.file_name().and_then(|s| s.to_str()))
                .unwrap_or("");
            if prefix.is_empty() {
                continue;
            }
            let enabled = settings.plugins.get(&format!("{prefix}@inline")).copied();
            if enabled == Some(false)
                || (enabled.is_none()
                    && m.as_ref()
                        .and_then(|v| v.get("defaultEnabled"))
                        .and_then(Value::as_bool)
                        == Some(false))
                || settings.managed_names.contains(&key(prefix))
            {
                continue;
            }
            names.insert(key(prefix));
            roots.extend(plugin_roots(
                &install,
                Scope::User,
                prefix,
                m.as_ref(),
                None,
                budget,
            ));
        }
    }
    let plugins_path = o
        .environment
        .get("CLAUDE_CODE_PLUGIN_CACHE_DIR")
        .filter(|s| !s.is_empty())
        .map(|s| resolve(base, &expand(&o.home, s)))
        .unwrap_or_else(|| o.config_dir.join("plugins"));
    let installed = budget
        .json(
            &plugins_path.join("installed_plugins.json"),
            REGISTRY,
            false,
        )
        .filter(|v| {
            v.get("plugins")
                .and_then(Value::as_object)
                .is_some_and(|m| m.values().all(Value::is_array))
        });
    let markets = budget.json(
        &plugins_path.join("known_marketplaces.json"),
        REGISTRY,
        false,
    );
    let workspace = o
        .cwd
        .as_ref()
        .map(|p| fs::canonicalize(p).unwrap_or_else(|_| lexical(p)));
    let workspace_repo = workspace.as_deref().and_then(plugin_repo_root);
    let mut claimed = names.clone();
    let mut marketplace_cache: BTreeMap<String, Value> = BTreeMap::new();
    if let Some(map) = installed
        .as_ref()
        .and_then(|v| v.get("plugins"))
        .and_then(Value::as_object)
    {
        let mut records: Vec<_> = map.iter().collect();
        records.sort_by_key(|(k, _)| *k);
        for (plugin_key, entries) in records {
            if budget.entries == 0 || budget.bytes == 0 {
                break;
            }
            budget.entry();
            if settings.plugins.get(plugin_key) != Some(&true) {
                continue;
            }
            let Some(entries) = entries.as_array() else {
                continue;
            };
            let mut applicable = Vec::new();
            for record in entries {
                if !budget.entry() {
                    break;
                }
                let Some(scope) = record.get("scope").and_then(Value::as_str) else {
                    continue;
                };
                if !["user", "managed", "project", "local"].contains(&scope) {
                    continue;
                }
                let Some(install) = record
                    .get("installPath")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                if scope == "project" || scope == "local" {
                    let Some(project) = record
                        .get("projectPath")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let project = resolve(base, Path::new(project));
                    if workspace.as_ref() != Some(&project)
                        && (workspace_repo.is_none()
                            || plugin_repo_root(&project) != workspace_repo)
                    {
                        continue;
                    }
                }
                applicable.push((scope, resolve(base, Path::new(install))));
            }
            let Some((scope, install)) = applicable
                .iter()
                .find(|(_, p)| p.exists())
                .or_else(|| applicable.first())
            else {
                continue;
            };
            let scope = if *scope == "user" || *scope == "managed" {
                Scope::User
            } else {
                Scope::Project
            };
            let m = manifest(install, budget);
            let prefix = m
                .as_ref()
                .and_then(|v| v.get("name"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| plugin_key.split('@').next().unwrap_or(""));
            if prefix.is_empty() || names.contains(&key(prefix)) {
                continue;
            }
            if install.exists() {
                claimed.insert(key(prefix));
            }
            let mut entry_skills = None;
            if let Some((plugin, market)) = plugin_key.rsplit_once('@') {
                if !marketplace_cache.contains_key(market) {
                    if let Some(location) = markets
                        .as_ref()
                        .and_then(|v| v.get(market))
                        .and_then(|v| v.get("installLocation"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        if let Some(v) = budget.json(
                            &Path::new(location).join(".claude-plugin/marketplace.json"),
                            REGISTRY,
                            false,
                        ) {
                            marketplace_cache.insert(market.to_owned(), v);
                        }
                    }
                }
                if let Some(entry) = marketplace_cache
                    .get(market)
                    .and_then(|v| v.get("plugins"))
                    .and_then(Value::as_array)
                    .and_then(|v| {
                        v.iter()
                            .find(|v| v.get("name").and_then(Value::as_str) == Some(plugin))
                    })
                {
                    if entry
                        .get("source")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.split(['/', '\\']).all(|s| s.is_empty() || s == "."))
                        && entry.get("skills").is_some()
                    {
                        entry_skills = Some(declared(entry.get("skills")));
                    }
                }
            }
            roots.extend(plugin_roots(
                install,
                scope,
                prefix,
                m.as_ref(),
                entry_skills.as_deref(),
                budget,
            ));
        }
    }
    if settings.hide_synced || !o.config_dir.join("plugins/synced").exists() {
        return roots;
    }
    let Some(bucket) = synced_bucket(o, budget) else {
        return roots;
    };
    let synced = o.config_dir.join("plugins/synced");
    if !synced.join(format!(".bucket-{bucket}")).exists() {
        return roots;
    }
    let bucket_path = synced.join(bucket);
    let synced_manifest = budget.json(&bucket_path.join("manifest.json"), REGISTRY, false);
    if let Some(rows) = synced_manifest
        .as_ref()
        .and_then(|v| v.get("plugins"))
        .and_then(Value::as_array)
    {
        for row in rows {
            if budget.bytes == 0 || !budget.entry() {
                break;
            }
            if row.get("pluginId").and_then(Value::as_str).is_none() {
                continue;
            }
            let Some(name) = row.get("name").and_then(Value::as_str) else {
                continue;
            };
            let name: String = name
                .chars()
                .map(|c| if "<>:\"|?*\\/".contains(c) { '_' } else { c })
                .collect();
            let name = name.trim_end_matches(['.', ' ']);
            if name.is_empty() || name.starts_with('.') {
                continue;
            }
            let generation = row
                .get("generation")
                .and_then(Value::as_u64)
                .filter(|n| *n >= 2);
            let install = bucket_path
                .join(generation.map_or_else(|| name.to_owned(), |n| format!("{name}~g{n}")));
            let m = manifest(&install, budget);
            let prefix = m
                .as_ref()
                .and_then(|v| v.get("name"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(name);
            let k = key(prefix);
            if claimed.contains(&k)
                || settings.plugins.iter().any(|(name, enabled)| {
                    !enabled
                        && name
                            .strip_suffix("@synced")
                            .is_some_and(|name| key(name) == k)
                })
            {
                continue;
            }
            claimed.insert(k);
            roots.extend(plugin_roots(
                &install,
                Scope::User,
                prefix,
                m.as_ref(),
                None,
                budget,
            ));
        }
    }
    roots
}
/// Discover the skills Claude can see in the selected instance and effective working directory.
/// Results are bounded and name-deduplicated in Claude's managed, user, project, launch, plugin order.
pub fn discover(o: &DiscoveryOptions) -> Vec<Skill> {
    let settings = read_settings(o);
    let mut roots = Vec::new();
    if let Some(dir) = &o.managed_dir {
        roots.push(Root {
            path: dir.join(".claude/skills"),
            scope: Scope::User,
            prefix: None,
        });
    }
    roots.push(Root {
        path: o.config_dir.join("skills"),
        scope: Scope::User,
        prefix: None,
    });
    if let Some(cwd) = &o.cwd {
        roots.push(Root {
            path: cwd.join(".claude/skills"),
            scope: Scope::Project,
            prefix: None,
        });
    }
    for dir in launch_directories(&o.launch_args, "--add-dir", true) {
        if dir.is_empty() || (o.cwd.is_none() && !Path::new(&dir).is_absolute()) {
            continue;
        }
        roots.push(Root {
            path: resolve(o.cwd.as_deref().unwrap_or(&o.home), Path::new(&dir))
                .join(".claude/skills"),
            scope: Scope::Project,
            prefix: None,
        });
    }
    let mut plugin_budget = Budget::new(2048, 8 * 1024 * 1024);
    roots.extend(plugin_discovery(o, &settings, &mut plugin_budget));
    let mut budget = Budget::new(4096, 16 * 1024 * 1024);
    let mut result = BTreeMap::new();
    for root in roots {
        if result.len() >= 256 || budget.bytes == 0 || !budget.entry() {
            break;
        }
        let single = root.prefix.is_some() && root.path.join("SKILL.md").exists();
        let entries = if single {
            if !budget.entry() {
                break;
            }
            root.path
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| vec![s.to_owned()])
                .unwrap_or_default()
        } else {
            budget.list(&root.path, usize::MAX)
        };
        for entry in entries {
            if result.len() >= 256 || budget.bytes == 0 {
                break;
            }
            let path = if single {
                root.path.join("SKILL.md")
            } else {
                root.path.join(&entry).join("SKILL.md")
            };
            let Some(contents) = budget.read(&path, SKILL) else {
                continue;
            };
            let Ok(fm) = frontmatter(&contents) else {
                continue;
            };
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let name = if let Some(prefix) = &root.prefix {
                let declared = if single {
                    fm.name.as_deref().unwrap_or("")
                } else {
                    ""
                };
                let declared = declared
                    .strip_prefix(&format!("{prefix}:"))
                    .unwrap_or(declared);
                let suffix = if declared.is_empty() { entry } else { declared };
                let suffix: String = suffix
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                            c
                        } else {
                            '-'
                        }
                    })
                    .collect();
                let name = format!("{prefix}:{suffix}");
                if !name.starts_with(|c: char| c.is_ascii_alphanumeric())
                    || !name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-'))
                    || !name.chars().any(|c| c.is_ascii_alphabetic())
                {
                    continue;
                }
                name
            } else {
                entry.to_owned()
            };
            if result.contains_key(&name) {
                continue;
            }
            let setting = if root.prefix.is_none() {
                settings.overrides.get(&name).map(String::as_str)
            } else {
                None
            };
            result.insert(
                name.clone(),
                Skill {
                    name,
                    path,
                    scope: root.scope,
                    description: fm.description,
                    enabled: setting != Some("off"),
                    user_invocation_only: fm.user_only || setting == Some("user-invocable-only"),
                    user_invocable: !fm.non_invocable,
                },
            );
        }
    }
    result.into_values().collect()
}
