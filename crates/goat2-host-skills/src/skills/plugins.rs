//! Bounded, symlink-safe plugin skill root discovery for Codex (`~/.codex`) and Claude
//! (`~/.claude`).
//!
//! Discovers `skills/` directories belonging to enabled plugins without ever executing plugin
//! code, traversing outside canonical plugin cache/install roots, or failing on missing or
//! malformed config files.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use goat2_contracts::SkillSource;
use serde_json::Value as JsonValue;

use super::{DiscoveredSkillRoot, MAX_SCAN, read_entries_lenient};

/// Maximum config file bytes read from `~/.codex/config.toml`, `~/.claude/settings.json`, or
/// `~/.claude/plugins/installed_plugins.json`.
const MAX_CONFIG_BYTES: usize = 1024 * 1024;

/// Strictly validates a plugin or marketplace identifier component (`[A-Za-z0-9._-]`, rejecting
/// empty strings, `.`, `..`, embedded `..`, path separators, NUL, or control characters).
pub fn is_valid_plugin_component(component: &str) -> bool {
    !component.is_empty()
        && component != "."
        && component != ".."
        && !component.contains("..")
        && component
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Splits a `"<plugin>@<marketplace>"` key and validates both components strictly.
fn parse_plugin_key(key: &str) -> Option<(&str, &str)> {
    let (plugin, marketplace) = key.split_once('@')?;
    if is_valid_plugin_component(plugin) && is_valid_plugin_component(marketplace) {
        Some((plugin, marketplace))
    } else {
        None
    }
}

/// Deterministic natural version comparator (ascending; callers reverse for latest-first).
///
/// Splits versions on `.`, `+`, and `-`, comparing numeric segments numerically and string
/// segments lexicographically. Treats missing trailing segments (`End`) as strictly between
/// string pre-release segments and numeric segments (`Str(_) < End < Num(_)`), yielding a
/// mathematically transitive total order with raw-string tie-breaking.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    #[derive(Eq, PartialEq)]
    enum Seg<'a> {
        Str(&'a str),
        End,
        Num(u128),
    }

    impl Ord for Seg<'_> {
        fn cmp(&self, other: &Self) -> Ordering {
            match (self, other) {
                (Self::Str(x), Self::Str(y)) => x.cmp(y),
                (Self::Num(x), Self::Num(y)) => x.cmp(y),
                (Self::End, Self::End) => Ordering::Equal,
                (Self::Str(_), Self::End | Self::Num(_)) => Ordering::Less,
                (Self::End, Self::Str(_)) => Ordering::Greater,
                (Self::End, Self::Num(_)) => Ordering::Less,
                (Self::Num(_), Self::Str(_) | Self::End) => Ordering::Greater,
            }
        }
    }

    impl PartialOrd for Seg<'_> {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }

    fn parse_seg(part: &str) -> Seg<'_> {
        if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) {
            part.parse::<u128>().map_or(Seg::Str(part), Seg::Num)
        } else {
            Seg::Str(part)
        }
    }

    let a_parts: Vec<Seg<'_>> = a.split(['.', '+', '-']).map(parse_seg).collect();
    let b_parts: Vec<Seg<'_>> = b.split(['.', '+', '-']).map(parse_seg).collect();
    let max_len = a_parts.len().max(b_parts.len());

    for i in 0..max_len {
        let sa = a_parts.get(i).unwrap_or(&Seg::End);
        let sb = b_parts.get(i).unwrap_or(&Seg::End);
        let ord = sa.cmp(sb);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.cmp(b)
}

/// Reads a bounded UTF-8 file up to `MAX_CONFIG_BYTES`. Returns `None` on missing/unreadable files.
fn read_bounded_text(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::new();
    let mut limited = file.take(MAX_CONFIG_BYTES as u64);
    limited.read_to_end(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

/// Picks the latest cached version directory under `<cache_root>/<marketplace>/<plugin>/`,
/// verifying canonical confinement inside `canon_cache_root` and verifying `<version>/skills`
/// stays canonically confined within `<version>`.
///
/// Returns `(skills_dir, canon_version_dir)`.
fn resolve_cached_plugin_skills(
    cache_root: &Path,
    marketplace: &str,
    plugin: &str,
) -> Option<(PathBuf, PathBuf)> {
    let canon_cache = fs::canonicalize(cache_root).ok()?;
    let plugin_cache_dir = cache_root.join(marketplace).join(plugin);
    let canon_plugin_dir = fs::canonicalize(&plugin_cache_dir).ok()?;
    if !canon_plugin_dir.starts_with(&canon_cache) {
        return None;
    }

    let mut versions: Vec<(String, PathBuf, PathBuf)> = Vec::new();
    for name in read_entries_lenient(&plugin_cache_dir) {
        if name == "." || name == ".." {
            continue;
        }
        let ver_dir = plugin_cache_dir.join(&name);
        if ver_dir.parent() != Some(plugin_cache_dir.as_path()) {
            continue;
        }
        let Ok(canon_ver) = fs::canonicalize(&ver_dir) else {
            continue;
        };
        if !canon_ver.is_dir() || !canon_ver.starts_with(&canon_cache) {
            continue;
        }
        versions.push((name, ver_dir, canon_ver));
    }

    // Latest version first (descending natural version order).
    versions.sort_by(|(a, _, _), (b, _, _)| compare_versions(b, a));

    let (_ver_name, ver_dir, canon_ver) = versions.into_iter().next()?;
    let skills_dir = ver_dir.join("skills");
    let canon_skills = fs::canonicalize(&skills_dir).ok()?;
    if !canon_skills.is_dir() || !canon_skills.starts_with(&canon_ver) {
        return None;
    }
    Some((skills_dir, canon_ver))
}

/// Resolves a local marketplace fallback `source` path from Codex `config.toml`.
fn resolve_codex_marketplace_fallback(
    config: &toml::Value,
    home_dir: &Path,
    marketplace: &str,
    plugin: &str,
) -> Option<(PathBuf, PathBuf)> {
    let source_str = config
        .get("marketplaces")
        .and_then(toml::Value::as_table)
        .and_then(|t| t.get(marketplace))
        .and_then(toml::Value::as_table)
        .and_then(|t| t.get("source"))
        .and_then(toml::Value::as_str)?
        .trim();
    if source_str.is_empty() {
        return None;
    }

    let source_path = if let Some(rest) = source_str.strip_prefix("~/") {
        home_dir.join(rest)
    } else if source_str == "~" {
        home_dir.to_path_buf()
    } else {
        PathBuf::from(source_str)
    };
    if !source_path.is_absolute() || !source_path.is_dir() {
        return None;
    }
    let canon_source = fs::canonicalize(&source_path).ok()?;
    if !canon_source.is_dir() {
        return None;
    }

    let mut candidates = vec![
        source_path.join(plugin).join("skills"),
        source_path.join("plugins").join(plugin).join("skills"),
    ];
    if plugin == marketplace {
        candidates.push(source_path.join("skills"));
    }

    for candidate in candidates {
        if !candidate.is_dir() {
            continue;
        }
        let Ok(canon_cand) = fs::canonicalize(&candidate) else {
            continue;
        };
        if canon_cand.is_dir() && canon_cand.starts_with(&canon_source) {
            return Some((candidate, canon_source));
        }
    }
    None
}

/// Discovers skill root directories from enabled Codex plugins under `<home>/.codex`.
pub fn discover_codex_plugin_roots(home_dir: &Path) -> Vec<DiscoveredSkillRoot> {
    let codex_dir = home_dir.join(".codex");
    let config_path = codex_dir.join("config.toml");
    let Some(raw) = read_bounded_text(&config_path) else {
        return Vec::new();
    };
    let Ok(config) = toml::from_str::<toml::Value>(&raw) else {
        return Vec::new();
    };
    let Some(plugins_table) = config.get("plugins").and_then(toml::Value::as_table) else {
        return Vec::new();
    };

    let mut enabled: Vec<(&str, &str)> = Vec::new();
    for (key, value) in plugins_table {
        if enabled.len() >= MAX_SCAN {
            break;
        }
        let is_enabled = value
            .as_table()
            .and_then(|t| t.get("enabled"))
            .and_then(toml::Value::as_bool)
            == Some(true);
        if !is_enabled {
            continue;
        }
        if let Some((plugin, marketplace)) = parse_plugin_key(key) {
            enabled.push((plugin, marketplace));
        }
    }
    enabled.sort_unstable();

    let cache_root = codex_dir.join("plugins").join("cache");
    let mut roots = Vec::new();
    let mut seen_paths = HashSet::new();

    for (plugin, marketplace) in enabled {
        let resolved = resolve_cached_plugin_skills(&cache_root, marketplace, plugin)
            .or_else(|| resolve_codex_marketplace_fallback(&config, home_dir, marketplace, plugin));
        if let Some((skills_dir, confinement_root)) = resolved
            && seen_paths.insert(skills_dir.clone())
        {
            roots.push(DiscoveredSkillRoot {
                path: skills_dir,
                source: SkillSource::Codex,
                plugin_name: Some(plugin.to_owned()),
                confinement_root: Some(confinement_root),
            });
        }
    }

    roots
}

/// Compares two paths by canonicalized equality, falling back to direct `Path` equality if
/// canonicalization fails.
fn paths_match(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if let (Ok(ca), Ok(cb)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        return ca == cb;
    }
    false
}

/// Parses `enabledPlugins` from `<home>/.claude/settings.json` when present as a JSON object.
fn read_claude_enabled_plugins(claude_dir: &Path) -> Option<BTreeMap<String, bool>> {
    let raw = read_bounded_text(&claude_dir.join("settings.json"))?;
    let parsed: JsonValue = serde_json::from_str(&raw).ok()?;
    let obj = parsed.get("enabledPlugins")?.as_object()?;
    let mut map = BTreeMap::new();
    for (k, v) in obj {
        if let Some(flag) = v.as_bool() {
            map.insert(k.clone(), flag);
        }
    }
    Some(map)
}

#[derive(Debug)]
struct ClaudeInstallEntry {
    install_path: PathBuf,
    scope: Option<String>,
    project_path: Option<PathBuf>,
    version: Option<String>,
}

fn parse_claude_install_entry(val: &JsonValue) -> Option<ClaudeInstallEntry> {
    let obj = val.as_object()?;
    let install_path = obj
        .get("installPath")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let scope = obj
        .get("scope")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let project_path = obj
        .get("projectPath")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let version = obj
        .get("version")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some(ClaudeInstallEntry {
        install_path: PathBuf::from(install_path),
        scope,
        project_path,
        version,
    })
}

/// Parses `<home>/.claude/plugins/installed_plugins.json` supporting both v2 (`{ version: 2,
/// plugins: { key: [ ... ] } }`) and v1 (`{ key: { installPath } }` or `{ plugins: { key: {
/// installPath } } }`).
fn read_claude_installed_plugins(claude_dir: &Path) -> BTreeMap<String, Vec<ClaudeInstallEntry>> {
    let Some(raw) = read_bounded_text(&claude_dir.join("plugins").join("installed_plugins.json"))
    else {
        return BTreeMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<JsonValue>(&raw) else {
        return BTreeMap::new();
    };
    let Some(root_obj) = parsed.as_object() else {
        return BTreeMap::new();
    };
    let plugins_obj = root_obj
        .get("plugins")
        .and_then(JsonValue::as_object)
        .unwrap_or(root_obj);

    let mut out: BTreeMap<String, Vec<ClaudeInstallEntry>> = BTreeMap::new();
    for (key, val) in plugins_obj {
        if out.len() >= MAX_SCAN {
            break;
        }
        let mut entries = Vec::new();
        if let Some(arr) = val.as_array() {
            for item in arr.iter().take(MAX_SCAN) {
                if let Some(entry) = parse_claude_install_entry(item) {
                    entries.push(entry);
                }
            }
        } else if let Some(entry) = parse_claude_install_entry(val) {
            entries.push(entry);
        }
        if !entries.is_empty() {
            out.insert(key.clone(), entries);
        }
    }
    out
}

/// Discovers skill root directories from enabled Claude plugins under `<home>/.claude`.
pub fn discover_claude_plugin_roots(
    home_dir: &Path,
    cwd: Option<&Path>,
) -> Vec<DiscoveredSkillRoot> {
    let policy = cwd
        .map(goat2_host_kit::workspace_policy::for_path)
        .unwrap_or_default();
    let claude_dir = home_dir.join(".claude");
    let enabled_map = read_claude_enabled_plugins(&claude_dir);
    let installed = read_claude_installed_plugins(&claude_dir);

    let is_enabled = |key: &str| -> bool {
        match &enabled_map {
            Some(map) => map.get(key) == Some(&true),
            None => true,
        }
    };

    let mut roots = Vec::new();
    let mut seen_paths = HashSet::new();
    let mut installed_keys = HashSet::new();

    // 1. Entries present in installed_plugins.json.
    for (key, mut entries) in installed {
        installed_keys.insert(key.clone());
        if !is_enabled(&key) {
            continue;
        }
        let Some((plugin, _marketplace)) = parse_plugin_key(&key) else {
            continue;
        };
        // Sort matching entries by version descending so newer versions take precedence.
        entries.sort_by(|a, b| match (&a.version, &b.version) {
            (Some(va), Some(vb)) => compare_versions(vb, va),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        });

        for entry in entries {
            let is_global_scope = matches!(
                entry.scope.as_deref(),
                None | Some("user") | Some("managed")
            );
            if policy.untrusted_project && !is_global_scope {
                continue;
            }
            if !is_global_scope {
                let matches = match (cwd, entry.project_path.as_deref()) {
                    (Some(c), Some(pp)) => paths_match(c, pp),
                    _ => false,
                };
                if !matches {
                    continue;
                }
            }
            let install_path = if entry.install_path.is_absolute() {
                entry.install_path.clone()
            } else if policy.untrusted_project {
                let Some(config) = policy.config_dir.as_ref() else {
                    continue;
                };
                let Ok(real) = fs::canonicalize(config.join(&entry.install_path)) else {
                    continue;
                };
                if !real.starts_with(config) {
                    continue;
                }
                real
            } else if let Some(c) = cwd {
                c.join(&entry.install_path)
            } else {
                continue;
            };
            if !install_path.is_dir() {
                continue;
            }
            let Ok(canon_install) = fs::canonicalize(&install_path) else {
                continue;
            };
            if !canon_install.is_dir()
                || goat2_host_kit::workspace_policy::for_path(&canon_install).untrusted_project
            {
                continue;
            }
            let skills_dir = install_path.join("skills");
            let Ok(canon_skills) = fs::canonicalize(&skills_dir) else {
                continue;
            };
            if !canon_skills.is_dir() || !canon_skills.starts_with(&canon_install) {
                continue;
            }
            if seen_paths.insert(skills_dir.clone()) {
                roots.push(DiscoveredSkillRoot {
                    path: skills_dir,
                    source: SkillSource::Claude,
                    plugin_name: Some(plugin.to_owned()),
                    confinement_root: Some(canon_install),
                });
            }
            // Take the first applicable install that exists for this plugin key (matching v1).
            break;
        }
    }

    // 2. Fallback: keys enabled in settings.json that are not present in installed_plugins.json.
    if let Some(map) = enabled_map {
        let cache_root = claude_dir.join("plugins").join("cache");
        for (key, flag) in map {
            if !flag || installed_keys.contains(&key) {
                continue;
            }
            let Some((plugin, marketplace)) = parse_plugin_key(&key) else {
                continue;
            };
            if let Some((skills_dir, confinement_root)) =
                resolve_cached_plugin_skills(&cache_root, marketplace, plugin)
                && seen_paths.insert(skills_dir.clone())
            {
                roots.push(DiscoveredSkillRoot {
                    path: skills_dir,
                    source: SkillSource::Claude,
                    plugin_name: Some(plugin.to_owned()),
                    confinement_root: Some(confinement_root),
                });
            }
        }
    }

    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_file(path: &Path, body: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, body).unwrap();
    }

    #[test]
    fn validates_plugin_components_and_compares_versions_deterministically() {
        assert!(is_valid_plugin_component("codexclaw"));
        assert!(is_valid_plugin_component("my.plugin_1-beta"));
        for bad in [
            "",
            ".",
            "..",
            "a..b",
            "a/b",
            "a\\b",
            "bad\0null",
            "bad\nline",
            "has space",
        ] {
            assert!(
                !is_valid_plugin_component(bad),
                "expected invalid component for {bad:?}"
            );
        }

        let mut versions = vec![
            "0.9.0",
            "1.2.0",
            "1.10.0",
            "1.2.0-rc1",
            "1.2.0-beta",
            "1.2.1",
            "2.0.0+build1",
            "2.0.0+build2",
        ];
        versions.sort_by(|a, b| compare_versions(b, a));
        assert_eq!(
            versions,
            vec![
                "2.0.0+build2",
                "2.0.0+build1",
                "1.10.0",
                "1.2.1",
                "1.2.0",
                "1.2.0-rc1",
                "1.2.0-beta",
                "0.9.0",
            ]
        );
    }

    #[test]
    fn codex_plugin_discovery_picks_latest_version_supports_fallback_and_ignores_disabled_or_bad_toml()
     {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();

        // Malformed TOML degrades cleanly.
        write_file(&home.join(".codex/config.toml"), "not = [valid toml");
        assert!(discover_codex_plugin_roots(home).is_empty());

        // Set up cached plugin with multiple versions + disabled plugin + local marketplace fallback.
        let local_mp = tmp.path().join("local-marketplace");
        write_file(
            &local_mp.join("plugins/local-tool/skills/helper/SKILL.md"),
            "---\nname: local-helper\n---\nLOCAL_BODY",
        );

        write_file(
            &home.join(".codex/plugins/cache/codexclaw/codexclaw/0.9.0/skills/loop/SKILL.md"),
            "OLD",
        );
        write_file(
            &home.join(".codex/plugins/cache/codexclaw/codexclaw/1.10.0/skills/loop/SKILL.md"),
            "LATEST",
        );
        write_file(
            &home.join(".codex/plugins/cache/codexclaw/codexclaw/1.2.0/skills/loop/SKILL.md"),
            "MIDDLE",
        );
        write_file(
            &home.join(".codex/plugins/cache/other/disabled-plug/1.0.0/skills/nope/SKILL.md"),
            "DISABLED",
        );

        let config = format!(
            r#"
[plugins."codexclaw@codexclaw"]
enabled = true

[plugins."disabled-plug@other"]
enabled = false

[plugins."local-tool@local-mp"]
enabled = true

[plugins."../escape@bad"]
enabled = true

[marketplaces.local-mp]
source = "{}"
"#,
            local_mp.to_string_lossy().replace('\\', "\\\\")
        );
        write_file(&home.join(".codex/config.toml"), &config);

        let roots = discover_codex_plugin_roots(home);
        assert_eq!(roots.len(), 2, "roots: {roots:?}");
        assert_eq!(roots[0].plugin_name.as_deref(), Some("codexclaw"));
        assert_eq!(roots[0].source, SkillSource::Codex);
        assert!(
            roots[0].path.ends_with("1.10.0/skills"),
            "expected latest version 1.10.0, got {:?}",
            roots[0].path
        );
        assert_eq!(roots[1].plugin_name.as_deref(), Some("local-tool"));
        assert_eq!(roots[1].source, SkillSource::Codex);
        assert!(roots[1].path.ends_with("plugins/local-tool/skills"));
    }

    #[cfg(unix)]
    #[test]
    fn codex_and_claude_plugin_discovery_reject_symlink_escapes() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let outside = tmp.path().join("outside");
        write_file(&outside.join("skills/leak/SKILL.md"), "SECRET");

        // Codex: version directory symlinked outside plugins/cache.
        let codex_plugin_dir = home.join(".codex/plugins/cache/mp/escaped");
        fs::create_dir_all(&codex_plugin_dir).unwrap();
        symlink(&outside, codex_plugin_dir.join("1.0.0")).unwrap();
        write_file(
            &home.join(".codex/config.toml"),
            "[plugins.\"escaped@mp\"]\nenabled = true\n",
        );
        assert!(discover_codex_plugin_roots(&home).is_empty());

        // Claude: installPath/skills symlinked outside installPath.
        let install_dir = home.join(".claude/plugins/cache/mp/escaped/1.0.0");
        fs::create_dir_all(&install_dir).unwrap();
        symlink(outside.join("skills"), install_dir.join("skills")).unwrap();
        write_file(
            &home.join(".claude/settings.json"),
            r#"{"enabledPlugins": {"escaped@mp": true}}"#,
        );
        let installed_json = serde_json::json!({
            "version": 2,
            "plugins": {
                "escaped@mp": [{
                    "installPath": install_dir.to_string_lossy(),
                    "scope": "user",
                    "version": "1.0.0"
                }]
            }
        });
        write_file(
            &home.join(".claude/plugins/installed_plugins.json"),
            &installed_json.to_string(),
        );
        assert!(discover_claude_plugin_roots(&home, None).is_empty());
    }

    #[test]
    fn claude_plugin_discovery_handles_v2_v1_enabled_project_scope_and_cache_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let project_a = tmp.path().join("proj-a");
        let project_b = tmp.path().join("proj-b");
        fs::create_dir_all(&project_a).unwrap();
        fs::create_dir_all(&project_b).unwrap();

        let user_install = home.join(".claude/plugins/cache/mp/user-plug/1.0.0");
        let proj_install = home.join(".claude/plugins/cache/mp/proj-plug/1.0.0");
        let disabled_install = home.join(".claude/plugins/cache/mp/off-plug/1.0.0");
        let fallback_install = home.join(".claude/plugins/cache/mp/cache-only/2.1.0");
        write_file(
            &user_install.join("skills/u-skill/SKILL.md"),
            "---\nname: u-skill\n---\nUSER",
        );
        write_file(
            &proj_install.join("skills/p-skill/SKILL.md"),
            "---\nname: p-skill\n---\nPROJ",
        );
        write_file(
            &disabled_install.join("skills/off/SKILL.md"),
            "---\nname: off\n---\nOFF",
        );
        write_file(
            &fallback_install.join("skills/fb/SKILL.md"),
            "---\nname: fb\n---\nFB",
        );

        write_file(
            &home.join(".claude/settings.json"),
            r#"{
                "enabledPlugins": {
                    "user-plug@mp": true,
                    "proj-plug@mp": true,
                    "off-plug@mp": false,
                    "cache-only@mp": true
                }
            }"#,
        );
        let installed_v2 = serde_json::json!({
            "version": 2,
            "plugins": {
                "user-plug@mp": [{
                    "installPath": user_install.to_string_lossy(),
                    "scope": "user",
                    "version": "1.0.0"
                }],
                "proj-plug@mp": [{
                    "installPath": proj_install.to_string_lossy(),
                    "scope": "project",
                    "projectPath": project_a.to_string_lossy(),
                    "version": "1.0.0"
                }],
                "off-plug@mp": [{
                    "installPath": disabled_install.to_string_lossy(),
                    "scope": "user",
                    "version": "1.0.0"
                }]
            }
        });
        write_file(
            &home.join(".claude/plugins/installed_plugins.json"),
            &installed_v2.to_string(),
        );

        // Matching cwd includes project-scoped plugin + user + cache fallback (excludes disabled).
        let roots_a = discover_claude_plugin_roots(&home, Some(&project_a));
        let names_a: Vec<Option<&str>> = roots_a.iter().map(|r| r.plugin_name.as_deref()).collect();
        assert_eq!(
            names_a,
            vec![Some("proj-plug"), Some("user-plug"), Some("cache-only")]
        );

        // Non-matching cwd excludes project-scoped plugin.
        let roots_b = discover_claude_plugin_roots(&home, Some(&project_b));
        let names_b: Vec<Option<&str>> = roots_b.iter().map(|r| r.plugin_name.as_deref()).collect();
        assert_eq!(names_b, vec![Some("user-plug"), Some("cache-only")]);

        // v1 format without enabledPlugins in settings.json includes installed entries.
        fs::remove_file(home.join(".claude/settings.json")).unwrap();
        let installed_v1 = serde_json::json!({
            "user-plug@mp": {
                "installPath": user_install.to_string_lossy()
            }
        });
        write_file(
            &home.join(".claude/plugins/installed_plugins.json"),
            &installed_v1.to_string(),
        );
        let roots_v1 = discover_claude_plugin_roots(&home, None);
        assert_eq!(roots_v1.len(), 1);
        assert_eq!(roots_v1[0].plugin_name.as_deref(), Some("user-plug"));
    }

    #[test]
    fn claude_plugin_discovery_scopes_local_resolves_relative_against_cwd_and_picks_first_version()
    {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let project_a = tmp.path().join("proj-a");
        let project_b = tmp.path().join("proj-b");
        fs::create_dir_all(&project_a).unwrap();
        fs::create_dir_all(&project_b).unwrap();

        // Local-scoped relative install inside project_a.
        write_file(
            &project_a.join(".claude/local-plug/skills/local-skill/SKILL.md"),
            "---\nname: local-skill\n---\nLOCAL",
        );

        // Two versions of a user plugin: only the highest valid version should be returned.
        let v1_install = tmp.path().join("multi-v1");
        let v2_install = tmp.path().join("multi-v2");
        write_file(
            &v1_install.join("skills/s/SKILL.md"),
            "---\nname: s\n---\nOLD",
        );
        write_file(
            &v2_install.join("skills/s/SKILL.md"),
            "---\nname: s\n---\nNEW",
        );

        write_file(
            &home.join(".claude/settings.json"),
            r#"{"enabledPlugins": {"local-plug@mp": true, "multi@mp": true}}"#,
        );
        let installed = serde_json::json!({
            "version": 2,
            "plugins": {
                "local-plug@mp": [{
                    "installPath": ".claude/local-plug",
                    "scope": "local",
                    "projectPath": project_a.to_string_lossy(),
                    "version": "1.0.0"
                }],
                "multi@mp": [
                    {
                        "installPath": v1_install.to_string_lossy(),
                        "scope": "user",
                        "version": "1.0.0"
                    },
                    {
                        "installPath": v2_install.to_string_lossy(),
                        "scope": "user",
                        "version": "2.0.0"
                    }
                ]
            }
        });
        write_file(
            &home.join(".claude/plugins/installed_plugins.json"),
            &installed.to_string(),
        );

        let roots_a = discover_claude_plugin_roots(&home, Some(&project_a));
        assert_eq!(roots_a.len(), 2);
        assert_eq!(roots_a[0].plugin_name.as_deref(), Some("local-plug"));
        assert_eq!(roots_a[1].plugin_name.as_deref(), Some("multi"));
        assert_eq!(roots_a[1].path, v2_install.join("skills"));

        // Non-matching project_b excludes local-scoped plugin, keeps only v2 of multi.
        let roots_b = discover_claude_plugin_roots(&home, Some(&project_b));
        assert_eq!(roots_b.len(), 1);
        assert_eq!(roots_b[0].plugin_name.as_deref(), Some("multi"));
        assert_eq!(roots_b[0].path, v2_install.join("skills"));
    }
}
