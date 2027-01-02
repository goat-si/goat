//! Startup and `goat2 doctor` hook validation adapter.
//! Discovers configured Claude Code and Codex hook files (managed, user, workspace, plugin)
//! using non-blocking regular-file reads and surfaces warnings through one unified callback.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use goat2_host_kit::hook_validation::{
    HookScope, HookTool, HookValidationEnv, HookValidationWarning, HookWarningCallback, TomlParser,
    read_hook_config_file, validate_hook_file_with_callback,
};
use serde_json::Value;

use super::{Area, Check, Status};

/// Directories and environment inputs used to discover and validate configured hooks.
#[derive(Debug, Clone)]
pub struct StartupHookPlaces {
    pub home: PathBuf,
    pub claude_dir: PathBuf,
    pub codex_dir: PathBuf,
    pub cwd: Option<PathBuf>,
    pub managed_paths: Vec<(HookTool, PathBuf)>,
    pub path_env: Option<OsString>,
}

impl StartupHookPlaces {
    /// Builds discovery places from the current account's home, `CLAUDE_CONFIG_DIR`,
    /// `CODEX_HOME`, `PATH`, and OS-standard managed hook paths.
    pub fn from_system(cwd: Option<&Path>) -> Option<Self> {
        let home = goat2_engine_api::home::home_dir()?;
        let moved = |var: &str, default: &str| {
            std::env::var_os(var)
                .filter(|v| !v.is_empty())
                .map_or_else(|| home.join(default), PathBuf::from)
        };
        let cwd = cwd
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .and_then(|p| p.canonicalize().ok())
            .filter(|p| p.is_dir());
        Some(Self {
            claude_dir: moved("CLAUDE_CONFIG_DIR", ".claude"),
            codex_dir: moved("CODEX_HOME", ".codex"),
            home,
            cwd,
            managed_paths: default_managed_hook_paths(),
            path_env: std::env::var_os("PATH"),
        })
    }

    /// Constructs explicit discovery places for isolated tests.
    pub fn with_dirs(
        home: PathBuf,
        cwd: Option<PathBuf>,
        managed_paths: Vec<(HookTool, PathBuf)>,
        path_env: Option<OsString>,
    ) -> Self {
        Self {
            claude_dir: home.join(".claude"),
            codex_dir: home.join(".codex"),
            home,
            cwd,
            managed_paths,
            path_env,
        }
    }

    fn workspace(&self) -> Option<&Path> {
        let cwd = self.cwd.as_deref()?;
        let home = self.home.canonicalize().ok();
        let cwd_real = cwd.canonicalize().ok();
        (home.is_none() || home != cwd_real).then_some(cwd)
    }

    fn project_levels(&self) -> Vec<PathBuf> {
        let Some(cwd) = self.workspace() else {
            return Vec::new();
        };
        let real = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        let up: Vec<&Path> = real.ancestors().collect();
        let root = up.iter().position(|dir| dir.join(".git").exists());
        up[..=root.unwrap_or(0)]
            .iter()
            .rev()
            .map(|p| p.to_path_buf())
            .collect()
    }
}

/// Standard administrator-managed hook config locations for the current OS.
pub fn default_managed_hook_paths() -> Vec<(HookTool, PathBuf)> {
    let claude = if cfg!(target_os = "macos") {
        "/Library/Application Support/ClaudeCode/managed-settings.json"
    } else if cfg!(windows) {
        r"C:\Program Files\ClaudeCode\managed-settings.json"
    } else {
        "/etc/claude-code/managed-settings.json"
    };
    let mut paths = vec![(HookTool::Claude, PathBuf::from(claude))];
    if cfg!(unix) {
        paths.push((HookTool::Codex, PathBuf::from("/etc/codex/hooks.json")));
    }
    paths
}

struct DiscoveredHookFile {
    tool: HookTool,
    scope: HookScope,
    path: PathBuf,
    plugin_root: Option<PathBuf>,
}

fn discover_hook_files(
    places: &StartupHookPlaces,
    parse_toml: Option<TomlParser<'_>>,
) -> Vec<DiscoveredHookFile> {
    let mut files = Vec::new();
    for (tool, path) in &places.managed_paths {
        files.push(DiscoveredHookFile {
            tool: *tool,
            scope: HookScope::Managed,
            path: path.clone(),
            plugin_root: None,
        });
    }
    files.push(DiscoveredHookFile {
        tool: HookTool::Claude,
        scope: HookScope::User,
        path: places.claude_dir.join("settings.json"),
        plugin_root: None,
    });
    files.push(DiscoveredHookFile {
        tool: HookTool::Codex,
        scope: HookScope::User,
        path: places.codex_dir.join("hooks.json"),
        plugin_root: None,
    });
    files.push(DiscoveredHookFile {
        tool: HookTool::Codex,
        scope: HookScope::User,
        path: places.codex_dir.join("config.toml"),
        plugin_root: None,
    });

    if let Some(ws) = places.workspace() {
        for rel in [".claude/settings.json", ".claude/settings.local.json"] {
            files.push(DiscoveredHookFile {
                tool: HookTool::Claude,
                scope: HookScope::Workspace,
                path: ws.join(rel),
                plugin_root: None,
            });
        }
        for dir in places.project_levels() {
            for name in ["hooks.json", "config.toml"] {
                files.push(DiscoveredHookFile {
                    tool: HookTool::Codex,
                    scope: HookScope::Workspace,
                    path: dir.join(".codex").join(name),
                    plugin_root: None,
                });
            }
        }
    }

    for (plugin_root, hooks_path) in discover_claude_plugin_hooks(places) {
        files.push(DiscoveredHookFile {
            tool: HookTool::Claude,
            scope: HookScope::Plugin,
            path: hooks_path,
            plugin_root: Some(plugin_root),
        });
    }

    if let Some(Ok(codex_cfg)) = read_hook_config_file(
        &places.codex_dir.join("config.toml"),
        HookScope::User,
        parse_toml,
    ) {
        for (plugin_root, hooks_path) in discover_codex_plugin_hooks(places, &codex_cfg) {
            files.push(DiscoveredHookFile {
                tool: HookTool::Codex,
                scope: HookScope::Plugin,
                path: hooks_path,
                plugin_root: Some(plugin_root),
            });
        }
    }

    let mut seen = HashSet::new();
    files.retain(|entry| seen.insert(entry.path.clone()));
    files
}

fn discover_claude_plugin_hooks(places: &StartupHookPlaces) -> Vec<(PathBuf, PathBuf)> {
    let read_json = |path: &Path, scope: HookScope| match read_hook_config_file(path, scope, None) {
        Some(Ok(v)) => v,
        _ => Value::Null,
    };
    let mut settings_files = vec![(places.claude_dir.join("settings.json"), HookScope::User)];
    if let Some(ws) = places.workspace() {
        settings_files.push((ws.join(".claude/settings.json"), HookScope::Workspace));
        settings_files.push((ws.join(".claude/settings.local.json"), HookScope::Workspace));
    }
    for (tool, path) in &places.managed_paths {
        if *tool == HookTool::Claude {
            settings_files.push((path.clone(), HookScope::Managed));
        }
    }
    let mut enabled: Option<HashMap<String, bool>> = None;
    for (path, scope) in settings_files {
        if let Some(map) = read_json(&path, scope)["enabledPlugins"].as_object() {
            let switches = map
                .iter()
                .map(|(k, v)| (k.clone(), *v == Value::Bool(true)));
            enabled.get_or_insert_default().extend(switches);
        }
    }
    let installed_val = read_json(
        &places.claude_dir.join("plugins/installed_plugins.json"),
        HookScope::User,
    );
    let Some(installed) = installed_val["plugins"]
        .as_object()
        .or_else(|| installed_val.as_object())
    else {
        return Vec::new();
    };
    let cwd_real = places.cwd.as_deref().and_then(|p| p.canonicalize().ok());
    let mut keys: Vec<&String> = installed.keys().collect();
    keys.sort();

    let mut out = Vec::new();
    for key in keys {
        let on = enabled
            .as_ref()
            .is_none_or(|switches| switches.get(key) == Some(&true));
        if !on {
            continue;
        }
        let installs = match &installed[key] {
            Value::Array(arr) => arr.as_slice(),
            one => std::slice::from_ref(one),
        };
        for install in installs {
            if let Some(project) = install["projectPath"].as_str() {
                let matches = Path::new(project)
                    .canonicalize()
                    .ok()
                    .is_some_and(|p| Some(p) == cwd_real);
                if !matches {
                    continue;
                }
            }
            if let Some(folder) = install["installPath"].as_str().map(PathBuf::from)
                && folder.is_absolute()
            {
                let hooks_json = folder.join("hooks/hooks.json");
                out.push((folder, hooks_json));
            }
        }
    }
    out
}

fn discover_codex_plugin_hooks(
    places: &StartupHookPlaces,
    config: &Value,
) -> Vec<(PathBuf, PathBuf)> {
    let cache = places.codex_dir.join("plugins/cache");
    let Some(plugins) = config["plugins"].as_object() else {
        return Vec::new();
    };
    let mut keys: Vec<&String> = plugins.keys().collect();
    keys.sort();
    let mut out = Vec::new();
    for key in keys {
        let plugin = &plugins[key];
        if plugin["enabled"] != Value::Bool(true) {
            continue;
        }
        let Some((name, market)) = key.split_once('@') else {
            continue;
        };
        if !is_plain_plugin_segment(name) || !is_plain_plugin_segment(market) {
            continue;
        }
        let versions_dir = cache.join(market).join(name);
        let Ok(entries) = std::fs::read_dir(&versions_dir) else {
            continue;
        };
        let mut versions: Vec<String> = entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|v| is_plain_plugin_segment(v))
            .collect();
        versions.sort();
        if let Some(latest) = versions.pop() {
            let root = versions_dir.join(latest);
            let hooks_json = root.join("hooks").join("hooks.json");
            out.push((root, hooks_json));
        }
    }
    out
}

fn is_plain_plugin_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && !seg.contains("..")
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn display_path_with_home(path: &Path, home: &Path) -> String {
    if let Ok(rel) = path.strip_prefix(home) {
        return format!("~/{}", rel.display());
    }
    if let (Ok(real_home), Ok(real_path)) = (home.canonicalize(), path.canonicalize())
        && let Ok(rel) = real_path.strip_prefix(&real_home)
    {
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

/// Validates all discovered hook config files, emitting each finding through `on_warning`.
pub fn validate_startup_hooks_with_callback(
    places: &StartupHookPlaces,
    parse_toml: Option<TomlParser<'_>>,
    on_warning: HookWarningCallback<'_>,
) -> Vec<HookValidationWarning> {
    let files = discover_hook_files(places, parse_toml);
    let mut warnings = Vec::new();
    for entry in files {
        let display = display_path_with_home(&entry.path, &places.home);
        let env = HookValidationEnv {
            home: Some(&places.home),
            path_env: places.path_env.as_deref(),
            cwd: places.cwd.as_deref(),
            plugin_root: entry.plugin_root.as_deref(),
        };
        let found = validate_hook_file_with_callback(
            entry.tool,
            entry.scope,
            &entry.path,
            &display,
            &env,
            parse_toml,
            on_warning,
        );
        warnings.extend(found);
    }
    warnings
}

/// Runs startup hook validation using the unified logging warning callback so malformed
/// or non-executable hooks are never ignored silently at host startup.
pub fn run_startup_hook_validation(
    places: &StartupHookPlaces,
    parse_toml: Option<TomlParser<'_>>,
) -> Vec<HookValidationWarning> {
    validate_startup_hooks_with_callback(places, parse_toml, &mut |warning| {
        tracing::warn!(
            code = ?warning.code,
            tool = warning.tool.id(),
            scope = ?warning.scope,
            source_path = %warning.source_path,
            event = warning.event.as_deref().unwrap_or(""),
            fix = %warning.fix,
            "{}",
            warning.summary
        );
    })
}

/// Converts hook validation warnings into deterministic `goat2 doctor` checks under [`Area::Hooks`].
pub fn checks_from_warnings(warnings: &[HookValidationWarning]) -> Vec<Check> {
    let mut seen = BTreeSet::new();
    let mut checks = Vec::new();
    for warning in warnings {
        let id = format!(
            "hooks.{}.{}",
            warning.tool.id(),
            warning.code.check_suffix()
        );
        if seen.insert((id.clone(), warning.summary.clone())) {
            checks.push(
                Check::new(Area::Hooks, id, Status::Warn, warning.summary.clone())
                    .fix(warning.fix.clone()),
            );
        }
    }
    checks
}

/// Validates configured hooks for `goat2 doctor` through the unified warning callback and returns
/// [`Check`] items for any warnings discovered.
pub fn doctor_hook_checks(
    places: &StartupHookPlaces,
    parse_toml: Option<TomlParser<'_>>,
) -> Vec<Check> {
    let mut collected = Vec::new();
    let _ = validate_startup_hooks_with_callback(places, parse_toml, &mut |warning| {
        collected.push(warning.clone());
    });
    checks_from_warnings(&collected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_host_kit::hook_validation::HookValidationCode;
    use serde_json::json;

    #[test]
    fn startup_and_doctor_validation_report_same_deterministic_warnings() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let work = dir.path().join("work");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(work.join(".claude")).unwrap();

        let non_exec = work.join("guard.sh");
        std::fs::write(&non_exec, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
        }

        let settings = json!({
            "hooks": {
                "PreTolUse": [{
                    "matcher": "[invalid",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "/no/such/security-hook --secret hunter2",
                            "timeout": -5
                        },
                        {
                            "type": "command",
                            "command": non_exec.display().to_string(),
                            "timeout": 7200
                        }
                    ]
                }]
            }
        });
        std::fs::write(
            work.join(".claude/settings.json"),
            serde_json::to_string_pretty(&settings).unwrap(),
        )
        .unwrap();

        let places =
            StartupHookPlaces::with_dirs(home, Some(work), Vec::new(), Some(OsString::new()));
        let startup_warnings = run_startup_hook_validation(&places, None);
        let codes: Vec<HookValidationCode> = startup_warnings.iter().map(|w| w.code).collect();
        assert!(
            codes.contains(&HookValidationCode::UnknownEvent),
            "{startup_warnings:?}"
        );
        assert!(
            codes.contains(&HookValidationCode::InvalidMatcher),
            "{startup_warnings:?}"
        );
        assert!(
            codes.contains(&HookValidationCode::MissingBinary),
            "{startup_warnings:?}"
        );
        assert!(
            codes.contains(&HookValidationCode::InvalidTimeout),
            "{startup_warnings:?}"
        );
        #[cfg(unix)]
        assert!(
            codes.contains(&HookValidationCode::NonExecutableBinary),
            "{startup_warnings:?}"
        );

        let checks = doctor_hook_checks(&places, None);
        let ids: Vec<&str> = checks.iter().map(|c| c.id.as_str()).collect();
        assert!(ids.contains(&"hooks.claude.unknownEvent"), "{checks:?}");
        assert!(ids.contains(&"hooks.claude.invalidMatcher"), "{checks:?}");
        assert!(ids.contains(&"hooks.claude.missingBinary"), "{checks:?}");
        assert!(ids.contains(&"hooks.claude.invalidTimeout"), "{checks:?}");
        #[cfg(unix)]
        assert!(
            ids.contains(&"hooks.claude.nonExecutableBinary"),
            "{checks:?}"
        );
        assert!(
            checks
                .iter()
                .all(|c| c.area == Area::Hooks && c.status == Status::Warn)
        );
        assert!(
            !format!("{checks:?}").contains("hunter2"),
            "hook warnings must never expose command arguments"
        );
    }
}
