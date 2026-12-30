//! Stat-stamped process-local cache for skill root discovery.
//!
//! Tracks every host, workspace, ancestor, harness, plugin, marketplace, and manifest path that
//! `discover_skill_roots_for_driver_with_host_root` depends on, including absent paths so creating
//! a previously missing config/manifest/parent directory flips `[None, None]` to `[Some(..), ..]`
//! and invalidates immediately.

use std::collections::{HashSet, VecDeque, hash_map::RandomState};
use std::fs;
use std::hash::{BuildHasher, Hash};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::super::harness::{ActiveHarness, Places};
use super::super::plugins::manifest::parse_json;
use super::super::safe_fs::{plain_relative, read_user_config};
use super::super::{MAX_SCAN, default_home_dir, read_entries_lenient, workspace};
use super::DiscoveredSkillRoot;

const ROOTS_CACHE_MAX_ENTRIES: usize = 64;
const ROOTS_CACHE_SETTLE: Duration = Duration::from_secs(2);
const MAX_ANCESTORS: usize = 8;

const HOME_MOVE_ENV_KEYS: &[&str] = &[
    "ASIDE_ACCOUNT",
    "ASIDE_HOME",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "COPILOT_HOME",
    "GEMINI_HOME",
    "GROK_HOME",
    "KIMI_CODE_HOME",
    "OMO_CODING_AGENT_DIR",
    "OMO_HOME",
    "OPENCODE_CONFIG_DIR",
    "PI_CODING_AGENT_DIR",
    "ProgramData",
    "ProgramFiles",
    "SENPI_CODING_AGENT_DIR",
    "XDG_CONFIG_HOME",
];

const WORKSPACE_WATCH_RELS: &[&str] = &[
    ".agents",
    ".agents/skills",
    ".agents/skills.json",
    ".agents/plugins",
    ".agents/plugins/marketplace.json",
    ".claude-plugin",
    ".claude-plugin/marketplace.json",
    ".claude",
    ".claude/skills",
    ".codex",
    ".codex/skills",
    ".gemini",
    ".gemini/skills",
    "skills",
    ".agent",
    ".agent/skills",
    "_agents",
    "_agents/skills",
    "_agent",
    "_agent/skills",
    ".grok",
    ".grok/skills",
    ".grok/plugins",
    ".opencode",
    ".opencode/skill",
    ".opencode/skills",
    ".pi",
    ".pi/skills",
    ".omo",
    ".omo/skills",
    ".fx",
    ".fx/skills",
    ".devin",
    ".devin/skills",
    ".cognition",
    ".cognition/skills",
    ".github",
    ".github/skills",
    ".omp",
    ".omp/skills",
    ".kimi-code",
    ".kimi-code/skills",
    ".cursor",
    ".cursor/skills",
];

const PLUGIN_MANIFEST_RELS: &[&str] = &[
    "plugin.json",
    ".claude-plugin",
    ".claude-plugin/plugin.json",
    ".codex-plugin",
    ".codex-plugin/plugin.json",
    ".grok-plugin",
    ".grok-plugin/plugin.json",
    ".kimi-plugin",
    ".kimi-plugin/plugin.json",
    ".plugin",
    ".plugin/plugin.json",
    ".github",
    ".github/plugin",
    ".github/plugin/plugin.json",
    "kimi.plugin.json",
];

const MARKETPLACE_RELS: &[&str] = &[
    ".agents",
    ".agents/plugins",
    ".agents/plugins/marketplace.json",
    ".claude-plugin",
    ".claude-plugin/marketplace.json",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PathStamp {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    size: u64,
    modified: i128,
    changed: i128,
}

#[cfg(unix)]
fn path_stamp(meta: std::io::Result<fs::Metadata>) -> Option<PathStamp> {
    use std::os::unix::fs::MetadataExt;
    let meta = meta.ok()?;
    let nanos = |seconds: i64, nanos: i64| i128::from(seconds) * 1_000_000_000 + i128::from(nanos);
    Some(PathStamp {
        device: meta.dev(),
        inode: meta.ino(),
        size: meta.size(),
        modified: nanos(meta.mtime(), meta.mtime_nsec()),
        changed: nanos(meta.ctime(), meta.ctime_nsec()),
    })
}

#[cfg(not(unix))]
fn path_stamp(_meta: std::io::Result<fs::Metadata>) -> Option<PathStamp> {
    None
}

fn stamp_pair(path: &Path) -> [Option<PathStamp>; 2] {
    [
        path_stamp(fs::symlink_metadata(path)),
        path_stamp(fs::metadata(path)),
    ]
}

fn settled_cutoff_nanos() -> Option<i128> {
    if !cfg!(unix) {
        return None;
    }
    let settled = SystemTime::now()
        .checked_sub(ROOTS_CACHE_SETTLE)?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    i128::try_from(settled).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RootsCacheKey {
    host_skills_dir: PathBuf,
    cwd: Option<PathBuf>,
    home_dir: Option<PathBuf>,
    active_source: Option<ActiveHarness>,
    existing_only: bool,
    env_hash: u64,
}

impl RootsCacheKey {
    pub(super) fn new(
        host_skills_dir: &Path,
        cwd: Option<&Path>,
        home_dir: Option<&Path>,
        active_source: Option<ActiveHarness>,
        existing_only: bool,
    ) -> Self {
        Self {
            host_skills_dir: host_skills_dir.to_path_buf(),
            cwd: cwd.map(Path::to_path_buf),
            home_dir: home_dir.map(Path::to_path_buf),
            active_source,
            existing_only,
            env_hash: roots_env_hash(home_dir),
        }
    }
}

struct CachedRootDiscovery {
    key: RootsCacheKey,
    watched: Vec<(PathBuf, [Option<PathStamp>; 2])>,
    trust_paths: Vec<(PathBuf, bool)>,
    roots: Vec<DiscoveredSkillRoot>,
}

static ROOTS_CACHE: LazyLock<Mutex<VecDeque<CachedRootDiscovery>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));
static ROOTS_ENV_SALT: LazyLock<RandomState> = LazyLock::new(RandomState::new);

fn roots_env_hash(home_dir: Option<&Path>) -> u64 {
    let mut hasher = ROOTS_ENV_SALT.build_hasher();
    let is_process_home = home_dir.is_some() && default_home_dir().as_deref() == home_dir;
    is_process_home.hash(&mut hasher);
    if is_process_home {
        for key in HOME_MOVE_ENV_KEYS {
            std::env::var_os(key).hash(&mut hasher);
        }
    }
    std::hash::Hasher::finish(&hasher)
}

pub(super) fn lookup(key: &RootsCacheKey) -> Option<Vec<DiscoveredSkillRoot>> {
    let settled = settled_cutoff_nanos()?;
    let candidate = {
        let cache = ROOTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.iter().find(|entry| entry.key == *key).map(|entry| {
            (
                entry.watched.clone(),
                entry.trust_paths.clone(),
                entry.roots.clone(),
            )
        })
    }?;
    let (watched, trust_paths, roots) = candidate;
    if trust_matches(&trust_paths) && stamps_match_and_settled(&watched, settled) {
        Some(roots)
    } else {
        None
    }
}

pub(super) fn store(
    key: RootsCacheKey,
    host_skills_dir: &Path,
    cwd: Option<&Path>,
    home_dir: Option<&Path>,
    levels: &[PathBuf],
    discovered: &[DiscoveredSkillRoot],
) {
    let Some(settled) = settled_cutoff_nanos() else {
        return;
    };
    let watched_paths = collect_watched_paths(host_skills_dir, cwd, home_dir, levels, discovered);
    let watched: Vec<(PathBuf, [Option<PathStamp>; 2])> = watched_paths
        .into_iter()
        .map(|p| {
            let st = stamp_pair(&p);
            (p, st)
        })
        .collect();
    let all_settled = watched
        .iter()
        .all(|(_, st)| st.iter().flatten().all(|s| s.changed < settled));
    if !all_settled {
        return;
    }

    let mut trust_paths = Vec::new();
    let mut seen_trust = HashSet::new();
    let mut record_trust = |p: &Path| {
        if seen_trust.insert(p.to_path_buf()) {
            trust_paths.push((
                p.to_path_buf(),
                goat2_host_kit::workspace_policy::for_path(p).untrusted_project,
            ));
        }
    };
    if let Some(cwd) = cwd {
        record_trust(cwd);
        for level in workspace::levels_of_any_trust(cwd, home_dir) {
            record_trust(&level);
        }
    }
    for level in levels {
        record_trust(level);
    }
    for root in discovered {
        record_trust(&root.path);
        if let Some(conf) = &root.confinement_root {
            record_trust(conf);
        }
    }

    let mut cache = ROOTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|entry| entry.key != key);
    while cache.len() >= ROOTS_CACHE_MAX_ENTRIES {
        cache.pop_front();
    }
    cache.push_back(CachedRootDiscovery {
        key,
        watched,
        trust_paths,
        roots: discovered.to_vec(),
    });
}

fn stamps_match_and_settled(watched: &[(PathBuf, [Option<PathStamp>; 2])], settled: i128) -> bool {
    watched.iter().all(|(path, saved)| {
        let now = stamp_pair(path);
        now == *saved && now.iter().flatten().all(|s| s.changed < settled)
    })
}

fn trust_matches(trust_paths: &[(PathBuf, bool)]) -> bool {
    trust_paths.iter().all(|(p, untrusted)| {
        goat2_host_kit::workspace_policy::for_path(p).untrusted_project == *untrusted
    })
}

struct WatchSet {
    paths: Vec<PathBuf>,
    seen: HashSet<PathBuf>,
}

impl WatchSet {
    fn new() -> Self {
        Self {
            paths: Vec::new(),
            seen: HashSet::new(),
        }
    }

    fn push(&mut self, path: PathBuf) {
        if self.seen.insert(path.clone()) {
            self.paths.push(path);
        }
    }

    fn push_with_parent(&mut self, path: PathBuf) {
        if let Some(parent) = path.parent() {
            self.push(parent.to_path_buf());
        }
        self.push(path);
    }

    fn push_plugin_dir(&mut self, dir: &Path) {
        self.push(dir.to_path_buf());
        self.push(dir.join("skills"));
        for rel in PLUGIN_MANIFEST_RELS {
            self.push(dir.join(rel));
        }
        let manifest_files = [
            "plugin.json",
            ".claude-plugin/plugin.json",
            ".codex-plugin/plugin.json",
            ".grok-plugin/plugin.json",
            ".kimi-plugin/plugin.json",
            ".plugin/plugin.json",
            ".github/plugin/plugin.json",
            "kimi.plugin.json",
        ];
        if let Some(file) = manifest_files
            .iter()
            .map(|rel| dir.join(rel))
            .find(|p| p.symlink_metadata().is_ok())
            && let Ok(Some(manifest)) = read_user_config(&file, parse_json)
        {
            let named: Vec<&str> = match manifest.get("skills") {
                Some(Value::String(one)) => vec![one.as_str()],
                Some(Value::Array(many)) => many.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            for raw in named.into_iter().take(MAX_SCAN) {
                if let Some(rel) = plain_relative(raw) {
                    self.push_manifest_skill_root(&dir.join(rel));
                }
            }
        }
    }

    fn push_manifest_skill_root(&mut self, folder: &Path) {
        self.push(folder.to_path_buf());
        self.push(folder.join("SKILL.md"));
        if folder.is_dir() {
            for name in read_entries_lenient(folder).into_iter().take(MAX_SCAN) {
                let child = folder.join(name);
                if child.is_dir() {
                    self.push(child.join("SKILL.md"));
                }
            }
        }
    }

    fn push_plugin_base(&mut self, base: &Path, grouped: bool) {
        self.push(base.to_path_buf());
        if !base.is_dir() {
            return;
        }
        let mut count = 0usize;
        for name in read_entries_lenient(base).into_iter().take(MAX_SCAN) {
            let child = base.join(name);
            if !child.is_dir() {
                continue;
            }
            self.push_plugin_dir(&child);
            count += 1;
            if grouped && count < MAX_SCAN {
                for sub in read_entries_lenient(&child).into_iter().take(MAX_SCAN) {
                    let grand = child.join(sub);
                    if grand.is_dir() {
                        self.push_plugin_dir(&grand);
                        count += 1;
                        if count >= MAX_SCAN {
                            break;
                        }
                    }
                }
            }
            if count >= MAX_SCAN {
                break;
            }
        }
    }

    fn push_versioned_plugin_cache(&mut self, cache: &Path) {
        self.push(cache.to_path_buf());
        if !cache.is_dir() {
            return;
        }
        let mut count = 0usize;
        for market in read_entries_lenient(cache).into_iter().take(MAX_SCAN) {
            let mdir = cache.join(market);
            if !mdir.is_dir() {
                continue;
            }
            self.push(mdir.clone());
            for plugin in read_entries_lenient(&mdir).into_iter().take(MAX_SCAN) {
                let pdir = mdir.join(plugin);
                if !pdir.is_dir() {
                    continue;
                }
                self.push(pdir.clone());
                for ver in read_entries_lenient(&pdir).into_iter().take(MAX_SCAN) {
                    let vdir = pdir.join(ver);
                    if vdir.is_dir() {
                        self.push_plugin_dir(&vdir);
                        count += 1;
                        if count >= MAX_SCAN {
                            return;
                        }
                    }
                }
            }
        }
    }

    fn push_marketplace_dir(&mut self, base: &Path) {
        self.push(base.to_path_buf());
        for rel in MARKETPLACE_RELS {
            self.push(base.join(rel));
        }
        self.push_marketplace_listed_plugins(base);
    }

    fn push_marketplace_listed_plugins(&mut self, base: &Path) {
        for rel in [
            ".agents/plugins/marketplace.json",
            ".claude-plugin/marketplace.json",
        ] {
            let file = base.join(rel);
            let Ok(Some(market)) = read_user_config(&file, parse_json) else {
                continue;
            };
            let below = match market
                .pointer("/metadata/pluginRoot")
                .and_then(Value::as_str)
                .and_then(plain_relative)
            {
                Some(root) => base.join(root),
                None => base.to_path_buf(),
            };
            let listed = market
                .get("plugins")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(MAX_SCAN);
            for plugin in listed {
                let Some(source) = plugin.get("source") else {
                    continue;
                };
                let raw = match source {
                    Value::String(path) => Some(path.as_str()),
                    _ if source.get("source").and_then(Value::as_str) == Some("local") => {
                        source.get("path").and_then(Value::as_str)
                    }
                    _ => None,
                };
                if let Some(raw) = raw
                    && let Some(rel_path) = plain_relative(raw)
                {
                    let dir = if raw.starts_with("./") {
                        base.join(rel_path)
                    } else {
                        below.join(rel_path)
                    };
                    self.push_plugin_dir(&dir);
                }
            }
        }
    }
}

fn collect_watched_paths(
    host_skills_dir: &Path,
    cwd: Option<&Path>,
    home_dir: Option<&Path>,
    levels: &[PathBuf],
    roots: &[DiscoveredSkillRoot],
) -> Vec<PathBuf> {
    let mut watch = WatchSet::new();
    watch.push_with_parent(host_skills_dir.to_path_buf());
    if let Some(parent) = host_skills_dir.parent() {
        watch.push(parent.join("provider-instances.json"));
        watch.push(parent.join("workspace-policy.json"));
    }

    if let Some(cwd) = cwd {
        watch.push(cwd.to_path_buf());
        watch.push(cwd.join(".git"));
        let homes = workspace::homes(home_dir);
        let anchor = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let anchor = goat2_engine_api::verbatim::plain_path(&anchor).into_owned();
        for ancestor in anchor.ancestors().skip(1).take(MAX_ANCESTORS) {
            if homes.iter().any(|h| h.starts_with(ancestor)) {
                break;
            }
            watch.push(ancestor.to_path_buf());
            watch.push(ancestor.join(".git"));
        }
    }

    for level in levels {
        watch.push(level.clone());
        for rel in WORKSPACE_WATCH_RELS {
            watch.push(level.join(rel));
        }
        watch.push_plugin_base(&level.join(".agents/plugins"), false);
        watch.push_plugin_base(&level.join(".grok/plugins"), true);
        watch.push_marketplace_listed_plugins(level);
        watch_skills_json(&mut watch, &level.join(".agents/skills.json"), |raw| {
            Some(level.join(plain_relative(raw)?))
        });
    }

    if let Some(home) = home_dir {
        watch_home_paths(&mut watch, home, cwd);
    }

    for root in roots {
        watch.push_with_parent(root.path.clone());
        watch.push(root.path.join("SKILL.md"));
        if let Some(conf) = &root.confinement_root {
            if root.plugin_name.is_some() {
                watch.push_plugin_dir(conf);
            } else {
                watch.push(conf.clone());
            }
        }
    }

    watch.paths
}

fn watch_home_paths(watch: &mut WatchSet, home: &Path, cwd: Option<&Path>) {
    watch.push(home.to_path_buf());
    watch.push(home.join(".config"));
    watch.push(home.join(".agents"));
    watch.push(home.join(".agents/skills"));
    watch.push_marketplace_dir(home);

    let places = Places::of(home);
    let gemini = places.gemini();
    watch.push_with_parent(gemini.clone());
    let gemini_config = gemini.join("config");
    watch.push(gemini_config.clone());
    watch.push(gemini_config.join("skills"));
    watch.push(gemini_config.join("skills.json"));
    watch.push_plugin_base(&gemini_config.join("plugins"), false);
    watch.push(gemini.join("antigravity-cli"));
    watch.push(gemini.join("antigravity-cli/skills"));
    watch_skills_json(&mut *watch, &gemini_config.join("skills.json"), |raw| {
        if let Some(rest) = raw.strip_prefix("~/") {
            return Some(home.join(plain_relative(rest)?));
        }
        let path = PathBuf::from(raw);
        if path.is_absolute() {
            Some(path)
        } else {
            Some(gemini_config.join(plain_relative(raw)?))
        }
    });

    let codex = places.codex();
    watch.push_with_parent(codex.clone());
    watch.push(codex.join("config.toml"));
    watch.push(codex.join("skills"));
    watch.push(codex.join("skills/.system"));
    watch.push(codex.join("plugins"));
    watch.push_versioned_plugin_cache(&codex.join("plugins/cache"));
    watch_codex_config(watch, &codex.join("config.toml"), home);

    let claude = places.claude();
    watch.push_with_parent(claude.clone());
    watch.push(claude.join("settings.json"));
    watch.push(claude.join("skills"));
    watch.push(claude.join("plugins"));
    watch.push(claude.join("plugins/installed_plugins.json"));
    watch.push(claude.join("plugins/known_marketplaces.json"));
    watch.push_versioned_plugin_cache(&claude.join("plugins/cache"));
    watch_claude_configs(watch, &claude, cwd);

    let aside = places.aside();
    watch.push_with_parent(aside.clone());
    watch.push(aside.join("accounts.json"));
    let aside_u = aside.join("u");
    watch.push(aside_u.clone());
    if aside_u.is_dir() {
        for id in read_entries_lenient(&aside_u).into_iter().take(MAX_SCAN) {
            let acc = aside_u.join(id);
            if !acc.is_dir() {
                continue;
            }
            watch.push(acc.clone());
            watch.push(acc.join("skills"));
            watch.push(acc.join("skills/user"));
            let agents = acc.join("agents");
            watch.push(agents.clone());
            if agents.is_dir() {
                for slug in read_entries_lenient(&agents).into_iter().take(MAX_SCAN) {
                    let adir = agents.join(slug);
                    if adir.is_dir() {
                        watch.push(adir.clone());
                        watch.push(adir.join("skills"));
                    }
                }
            }
        }
    }

    let grok = places.grok();
    watch.push_with_parent(grok.clone());
    watch.push(grok.join("config.toml"));
    watch.push(grok.join("skills"));
    watch.push_plugin_base(&grok.join("plugins"), true);
    watch.push_plugin_base(&grok.join("installed-plugins"), true);

    for dir in places.opencode() {
        watch.push_with_parent(dir.clone());
        watch.push(dir.join("skill"));
        watch.push(dir.join("skills"));
    }

    let pi = places.pi();
    watch.push_with_parent(pi.clone());
    watch.push(pi.join("skills"));

    let omo = places.omo();
    watch.push_with_parent(omo.clone());
    watch.push(omo.join("skills"));

    watch.push(home.join(".fx"));
    watch.push(home.join(".fx/skills"));
    watch.push(home.join(".config/devin"));
    watch.push(home.join(".config/devin/skills"));
    watch.push(home.join(".config/cognition"));
    watch.push(home.join(".config/cognition/skills"));

    let copilot = places.copilot();
    watch.push_with_parent(copilot.clone());
    watch.push(copilot.join("settings.json"));
    watch.push(copilot.join("skills"));
    watch.push_plugin_base(&copilot.join("installed-plugins"), true);

    watch.push(home.join(".omp"));
    watch.push(home.join(".omp/agent"));
    watch.push(home.join(".omp/agent/skills"));

    let kimi = places.kimi();
    watch.push_with_parent(kimi.clone());
    watch.push(kimi.join("skills"));
    watch.push(kimi.join("plugins"));
    watch.push(kimi.join("plugins/installed.json"));
    watch_kimi_installed(watch, &kimi.join("plugins"));

    watch.push(home.join(".cursor"));
    watch.push(home.join(".cursor/skills"));

    if default_home_dir().as_deref() == Some(home) {
        watch_system_admin_dirs(watch);
    }
}

fn watch_system_admin_dirs(watch: &mut WatchSet) {
    #[cfg(unix)]
    {
        watch.push(PathBuf::from("/etc/codex"));
        watch.push(PathBuf::from("/etc/codex/skills"));
        #[cfg(target_os = "macos")]
        {
            watch.push(PathBuf::from("/Library/Application Support/ClaudeCode"));
            watch.push(PathBuf::from(
                "/Library/Application Support/ClaudeCode/.claude",
            ));
            watch.push(PathBuf::from(
                "/Library/Application Support/ClaudeCode/.claude/skills",
            ));
        }
        #[cfg(not(target_os = "macos"))]
        {
            watch.push(PathBuf::from("/etc/claude-code"));
            watch.push(PathBuf::from("/etc/claude-code/.claude"));
            watch.push(PathBuf::from("/etc/claude-code/.claude/skills"));
        }
    }
    #[cfg(windows)]
    {
        if let Some(pd) = std::env::var_os("ProgramData").map(PathBuf::from)
            && pd.is_absolute()
        {
            watch.push(pd.join("OpenAI"));
            watch.push(pd.join("OpenAI").join("Codex"));
            watch.push(pd.join("OpenAI").join("Codex").join("skills"));
        }
        if let Some(pf) = std::env::var_os("ProgramFiles").map(PathBuf::from)
            && pf.is_absolute()
        {
            let base = pf.join("ClaudeCode");
            watch.push(base.clone());
            watch.push(base.join(".claude"));
            watch.push(base.join(".claude").join("skills"));
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = watch;
    }
}

fn watch_skills_json(watch: &mut WatchSet, file: &Path, resolve: impl Fn(&str) -> Option<PathBuf>) {
    let Ok(Some(value)) = read_user_config(file, parse_json) else {
        return;
    };
    let entries = value
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(MAX_SCAN);
    for entry in entries {
        let raw = entry
            .as_str()
            .or_else(|| entry.get("path").and_then(Value::as_str));
        if let Some(path) = raw.and_then(&resolve) {
            watch.push_with_parent(path.clone());
            watch.push_manifest_skill_root(&path);
        }
    }
}

fn watch_codex_config(watch: &mut WatchSet, file: &Path, home: &Path) {
    let Ok(Some(config)) = read_user_config(file, |raw| toml::from_str::<toml::Value>(raw).ok())
    else {
        return;
    };
    let Some(markets) = config.get("marketplaces").and_then(toml::Value::as_table) else {
        return;
    };
    for market in markets.values().take(MAX_SCAN) {
        let Some(raw) = market.get("source").and_then(toml::Value::as_str) else {
            continue;
        };
        let path = Path::new(raw.trim());
        let dir = match path.strip_prefix("~") {
            Ok(rest) => home.join(rest),
            Err(_) => path.to_path_buf(),
        };
        if dir.is_absolute() {
            watch.push_marketplace_dir(&dir);
            watch.push_plugin_base(&dir, false);
            watch.push_plugin_base(&dir.join("plugins"), false);
        }
    }
}

fn watch_claude_configs(watch: &mut WatchSet, claude: &Path, cwd: Option<&Path>) {
    let policy = cwd
        .map(goat2_host_kit::workspace_policy::for_path)
        .unwrap_or_default();
    let installed_file = claude.join("plugins/installed_plugins.json");
    if let Ok(Some(Value::Object(root))) = read_user_config(&installed_file, parse_json) {
        let plugins = root
            .get("plugins")
            .and_then(Value::as_object)
            .unwrap_or(&root);
        let mut count = 0usize;
        for value in plugins.values().take(MAX_SCAN) {
            let items: Vec<&Value> = match value {
                Value::Array(arr) => arr.iter().take(MAX_SCAN).collect(),
                one => vec![one],
            };
            for item in items {
                let Some(raw) = item
                    .get("installPath")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let path = PathBuf::from(raw);
                let resolved = if path.is_absolute() {
                    Some(path)
                } else if let Some(below) = plain_relative(raw) {
                    if policy.untrusted_project {
                        policy.config_dir.as_ref().map(|cfg| cfg.join(&below))
                    } else {
                        cwd.map(|c| c.join(&below))
                    }
                } else {
                    None
                };
                if let Some(dir) = resolved {
                    watch.push_with_parent(dir.clone());
                    watch.push_plugin_dir(&dir);
                    count += 1;
                    if count >= MAX_SCAN {
                        break;
                    }
                }
            }
            if count >= MAX_SCAN {
                break;
            }
        }
    }

    let markets_file = claude.join("plugins/known_marketplaces.json");
    if let Ok(Some(Value::Object(markets))) = read_user_config(&markets_file, parse_json) {
        for market in markets.values().take(MAX_SCAN) {
            if let Some(raw) = market
                .get("installLocation")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let dir = PathBuf::from(raw);
                if dir.is_absolute() {
                    watch.push_with_parent(dir.clone());
                    watch.push_marketplace_dir(&dir);
                }
            }
        }
    }
}

fn watch_kimi_installed(watch: &mut WatchSet, plugins_dir: &Path) {
    let Ok(Some(file)) = read_user_config(&plugins_dir.join("installed.json"), parse_json) else {
        return;
    };
    let listed = file.get("plugins").unwrap_or(&file);
    let entries: Vec<&Value> = match listed {
        Value::Array(list) => list.iter().take(MAX_SCAN).collect(),
        Value::Object(map) => map.values().take(MAX_SCAN).collect(),
        _ => Vec::new(),
    };
    for entry in entries {
        let Some(raw) = ["root", "path", "installPath"]
            .iter()
            .find_map(|k| entry.get(*k).and_then(Value::as_str))
        else {
            continue;
        };
        let path = PathBuf::from(raw);
        let dir = if path.is_absolute() {
            Some(path)
        } else {
            plain_relative(raw).map(|below| plugins_dir.join(below))
        };
        if let Some(dir) = dir {
            watch.push_with_parent(dir.clone());
            watch.push_plugin_dir(&dir);
        }
    }
}
