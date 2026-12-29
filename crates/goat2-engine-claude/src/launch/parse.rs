use super::*;

pub(crate) use goat2_usage::claude::launch::valid_auto_compact_window;

/// Expand a leading `~`, `~/`, or `~\` against `home`. Leaves `~user/...`, absolute, and
/// relative paths unchanged.
pub(crate) fn expand_tilde(path: &str, home: Option<&Path>) -> PathBuf {
    let Some(home) = home.filter(|h| !h.as_os_str().is_empty()) else {
        return PathBuf::from(path);
    };
    if path == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        return if rest.is_empty() {
            home.to_path_buf()
        } else {
            home.join(rest)
        };
    }
    PathBuf::from(path)
}

fn lookup_env_with_override(instance_env: &[(String, String)], key: &str) -> Option<String> {
    if let Some((_, val)) = instance_env
        .iter()
        .rev()
        .find(|(k, _)| goat2_engine_api::process::env_name_matches(k, key))
    {
        return Some(val.clone());
    }
    std::env::var(key).ok()
}

pub(crate) fn host_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

/// Resolve the effective user home directory (`HOME`, falling back to `USERPROFILE`), respecting
/// explicit instance environment overrides (including an empty `HOME` shadowing the host env).
pub(crate) fn resolve_home_dir(instance_env: &[(String, String)]) -> Option<PathBuf> {
    lookup_env_with_override(instance_env, "HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| lookup_env_with_override(instance_env, "USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

/// Expand tilde prefixes (`~`, `~/`, `~\`) for an instance-configured `CLAUDE_CONFIG_DIR`.
pub(crate) fn expand_instance_config_dir(raw: &str, home: Option<&Path>) -> PathBuf {
    expand_tilde(raw.trim(), home)
}

/// Resolve an explicit `CLAUDE_CONFIG_DIR` override.
///
/// Instance-configured `CLAUDE_CONFIG_DIR` values expand leading `~`, `~/`, and `~\` against
/// `home` so `"~/.claude-alt"` is never treated as relative to `cwd`; an explicit empty value
/// clears any inherited override. Inherited host `CLAUDE_CONFIG_DIR` values stay literal (no
/// tilde expansion) so platform keychain login keys remain intact.
pub(crate) fn resolve_claude_config_dir_override_with_inherited(
    instance_env: &[(String, String)],
    inherited_config_dir: Option<&str>,
    home: Option<&Path>,
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    let resolve_relative = |path: PathBuf| {
        if path.is_absolute() {
            path
        } else if let Some(base) = cwd.filter(|p| !p.as_os_str().is_empty()) {
            base.join(path)
        } else {
            path
        }
    };
    if let Some((_, raw)) = instance_env
        .iter()
        .rev()
        .find(|(k, _)| goat2_engine_api::process::env_name_matches(k, "CLAUDE_CONFIG_DIR"))
    {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        return Some(resolve_relative(expand_instance_config_dir(trimmed, home)));
    }
    let inherited = inherited_config_dir
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    Some(resolve_relative(PathBuf::from(inherited)))
}

pub(crate) fn resolve_claude_config_dir_override(
    instance_env: &[(String, String)],
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    let inherited = std::env::var("CLAUDE_CONFIG_DIR").ok();
    let home = resolve_home_dir(instance_env);
    resolve_claude_config_dir_override_with_inherited(
        instance_env,
        inherited.as_deref(),
        home.as_deref(),
        cwd,
    )
}

pub(crate) fn resolve_claude_config_dir_with_inherited(
    instance_env: &[(String, String)],
    inherited_config_dir: Option<&str>,
    home: Option<&Path>,
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    resolve_claude_config_dir_override_with_inherited(instance_env, inherited_config_dir, home, cwd)
        .or_else(|| {
            home.filter(|h| !h.as_os_str().is_empty())
                .map(|h| h.join(".claude"))
        })
}

pub(crate) fn resolve_claude_config_dir(
    instance_env: &[(String, String)],
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    let inherited = std::env::var("CLAUDE_CONFIG_DIR").ok();
    let home = resolve_home_dir(instance_env);
    resolve_claude_config_dir_with_inherited(
        instance_env,
        inherited.as_deref(),
        home.as_deref(),
        cwd,
    )
}

pub(crate) fn resolve_path(cwd: &str, path: &str) -> PathBuf {
    let expanded = expand_tilde(path, host_home_dir().as_deref());
    if expanded.is_absolute() {
        expanded
    } else {
        Path::new(if cwd.is_empty() { "." } else { cwd }).join(expanded)
    }
}

/// v1 `claudeMcpProxyBypassEnvironment`: exempt the MCP host from any proxy.
pub(super) fn proxy_bypass(url: &str, instance_env: &[(String, String)]) -> Vec<(String, String)> {
    let host = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split(['/', '?'])
        .next()
        .unwrap_or_default();
    let host = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or_default()
    } else {
        host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
    };
    let lookup = |key: &str| {
        instance_env
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var(key).ok())
    };
    let lower = lookup("no_proxy");
    let existing = lookup("NO_PROXY").or(lower.clone()).unwrap_or_default();
    let mut entries: Vec<String> = existing
        .split(',')
        .map(|entry| entry.trim().to_string())
        .filter(|entry| !entry.is_empty())
        .collect();
    if host.is_empty() || entries.iter().any(|entry| entry == "*" || entry == host) {
        return Vec::new();
    }
    entries.push(host.to_string());
    let value = entries.join(",");
    let mut out = vec![("NO_PROXY".to_string(), value.clone())];
    if lower.is_some() {
        out.push(("no_proxy".to_string(), value));
    }
    out
}

/// The environment variables Claude Code ends up with (v1 resolveToolSearchOverride,
/// ClaudeAdapterV2.ts:2352-2362): the launch arguments' settings env, then local, project and user
/// settings files (the Claude home's `settings.json`), then the instance and process environment.
pub(super) struct ConfiguredEnv<'a> {
    settings: Vec<Value>,
    instance: &'a [(String, String)],
}

impl<'a> ConfiguredEnv<'a> {
    pub(super) fn read(
        launch_settings: &Map<String, Value>,
        cwd: &str,
        options: &'a LaunchOptions,
    ) -> Self {
        let mut settings = vec![Value::Object(launch_settings.clone())];
        let cwd_path = (!cwd.is_empty()).then_some(Path::new(cwd));
        if let Some(config_dir) = resolve_claude_config_dir(&options.env, cwd_path) {
            let files = crate::usage::settings_files(cwd, &config_dir).into_iter();
            settings.extend(files.filter_map(|file| {
                crate::project_mcp::read_regular_file_capped(
                    &file,
                    crate::project_mcp::MAX_APPROVAL_FILE_BYTES,
                )
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            }));
        }
        Self {
            settings,
            instance: &options.env,
        }
    }

    fn in_settings<'b>(&'b self, name: &'b str) -> impl Iterator<Item = &'b Value> {
        let values = self.settings.iter();
        values.filter_map(move |settings| settings.get("env")?.get(name))
    }

    /// The first text value.
    pub(super) fn get(&self, name: &str) -> Option<String> {
        self.in_settings(name)
            .find_map(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                let set = self.instance.iter().rev();
                set.clone()
                    .find(|(k, _)| goat2_engine_api::process::env_name_matches(k, name))
                    .map(|(_, v)| v.clone())
            })
            .or_else(|| std::env::var(name).ok())
    }

    /// Whether `name` is set to anything, text or not.
    pub(super) fn is_set(&self, name: &str) -> bool {
        self.in_settings(name).any(|value| !value.is_null()) || self.get(name).is_some()
    }

    /// `name` as a count, written as a number or as text.
    pub(super) fn count(&self, name: &str) -> Option<u64> {
        self.in_settings(name)
            .find_map(Value::as_u64)
            .or_else(|| self.get(name)?.trim().parse().ok())
    }
}

/// v1 `claudeToolSearchOverride` (ClaudeAdapterV2.ts:560-574): `auto` or `auto:N` with N in
/// 1..=99 (Claude Code clamps N to 0..=100; an unparsable N counts as `auto`) becomes `true`;
/// `auto:0` already means on and `auto:100` off.
pub fn tool_search_override(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return false;
    };
    if value == "auto" {
        return true;
    }
    let Some(percent) = value.strip_prefix("auto:") else {
        return false;
    };
    match parse_claude_integer(percent) {
        None => true,
        Some(n) => {
            let clamped = n.clamp(0, 100);
            clamped > 0 && clamped < 100
        }
    }
}

/// v1 `parseClaudeInteger` (ClaudeQueryFlags.ts:21-33, Claude Code 2.1.310's `auto:N` parse):
/// scientific notation counts when it is an integer, grouped digits (`1_000`, `1,000`,
/// `1 000`) are joined, anything else is JavaScript `parseInt` (leading digits). None is NaN.
pub fn parse_claude_integer(text: &str) -> Option<i64> {
    let value = text.trim();
    if value.len() <= 32
        && let Some((mantissa, exponent)) = value.split_once(['e', 'E'])
        && is_decimal(mantissa)
        && is_signed_digits(exponent)
    {
        let number: f64 = value.parse().ok()?;
        return (number.is_finite() && number.fract() == 0.0).then_some(number as i64);
    }
    if value.len() <= 32
        && let Some(joined) = grouped_integer(value)
    {
        return joined.parse().ok();
    }
    // parseInt: optional sign, then the leading run of digits.
    let (sign, rest) = match value.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, value.strip_prefix('+').unwrap_or(value)),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<i64>().ok().map(|n| sign * n)
}

/// The mantissa of v1's scientific pattern: `[+-]?(\d+(\.\d*)?|\.\d+)`.
pub(super) fn is_decimal(text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let all_digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    match unsigned.split_once('.') {
        Some((whole, fraction)) => {
            all_digits(whole) && all_digits(fraction) && !(whole.is_empty() && fraction.is_empty())
        }
        None => !unsigned.is_empty() && all_digits(unsigned),
    }
}

pub(super) fn is_signed_digits(text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    !unsigned.is_empty() && unsigned.chars().all(|c| c.is_ascii_digit())
}

/// v1 `[+-]?\d{1,3}([_,\u00A0\u202F ])\d{3}(?:\1\d{3})*`: the digits joined.
pub(super) fn grouped_integer(text: &str) -> Option<String> {
    let (sign, rest) = match text.strip_prefix(['+', '-']) {
        Some(rest) => (&text[..1], rest),
        None => ("", text),
    };
    let separator = rest.chars().find(|c| !c.is_ascii_digit())?;
    if !['_', ',', '\u{00A0}', '\u{202F}', ' '].contains(&separator) {
        return None;
    }
    let groups: Vec<&str> = rest.split(separator).collect();
    let first = groups.first()?;
    let valid = (1..=3).contains(&first.len())
        && groups.len() >= 2
        && first.chars().all(|c| c.is_ascii_digit())
        && groups[1..]
            .iter()
            .all(|g| g.len() == 3 && g.chars().all(|c| c.is_ascii_digit()));
    valid.then(|| format!("{sign}{}", groups.concat()))
}

#[cfg(test)]
mod config_dir_tests {
    use super::*;

    fn test_abs_path(unix: &str, windows: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(windows)
        } else {
            PathBuf::from(unix)
        }
    }

    #[test]
    fn expand_tilde_handles_bare_forward_backslash_and_non_tilde_paths() {
        let home = test_abs_path("/users/alice", r"C:\Users\alice");
        let abs = test_abs_path("/abs/claude", r"C:\abs\claude");
        assert_eq!(expand_tilde("~", Some(&home)), home);
        assert_eq!(expand_tilde("~/", Some(&home)), home);
        assert_eq!(expand_tilde(r"~\", Some(&home)), home);
        assert_eq!(
            expand_tilde("~/.claude-alt", Some(&home)),
            home.join(".claude-alt")
        );
        assert_eq!(
            expand_tilde(r"~\.claude-alt", Some(&home)),
            home.join(".claude-alt")
        );
        assert_eq!(expand_tilde(&abs.to_string_lossy(), Some(&home)), abs);
        assert_eq!(
            expand_tilde("~other/.claude", Some(&home)),
            PathBuf::from("~other/.claude")
        );
        assert_eq!(
            expand_tilde("~/.claude-alt", None),
            PathBuf::from("~/.claude-alt")
        );
    }

    #[test]
    fn config_dir_resolution_expands_instance_tilde_and_keeps_inherited_literal() {
        let home = test_abs_path("/users/alice", r"C:\Users\alice");
        let cwd = test_abs_path("/work/repo", r"C:\work\repo");
        let abs_cfg = test_abs_path("/abs/cfg", r"C:\abs\cfg");
        let abs_cfg_str = abs_cfg.to_string_lossy().into_owned();
        let inherited_ignored = test_abs_path("/inherited/ignored", r"C:\inherited\ignored");
        let inherited_ignored_str = inherited_ignored.to_string_lossy().into_owned();
        let inherited_claude = test_abs_path("/inherited/claude", r"C:\inherited\claude");
        let inherited_claude_str = inherited_claude.to_string_lossy().into_owned();

        // Instance-configured bare `~`, `~/sub`, `~\sub`, and absolute paths.
        for (raw, expected) in [
            ("~", home.clone()),
            ("~/sub", home.join("sub")),
            (r"~\sub", home.join("sub")),
            (abs_cfg_str.as_str(), abs_cfg.clone()),
        ] {
            let instance_env = vec![("CLAUDE_CONFIG_DIR".into(), raw.into())];
            assert_eq!(
                resolve_claude_config_dir_with_inherited(
                    &instance_env,
                    Some(&inherited_ignored_str),
                    Some(&home),
                    Some(&cwd),
                ),
                Some(expected),
                "instance CLAUDE_CONFIG_DIR={raw}"
            );
        }

        // Inherited host CLAUDE_CONFIG_DIR stays literal (never tilde-expanded) so keychain keys stay intact.
        assert_eq!(
            resolve_claude_config_dir_with_inherited(
                &[],
                Some("~/.claude-keychain"),
                Some(&home),
                None,
            ),
            Some(PathBuf::from("~/.claude-keychain"))
        );
        assert_eq!(
            resolve_claude_config_dir_with_inherited(
                &[],
                Some(&inherited_claude_str),
                Some(&home),
                Some(&cwd),
            ),
            Some(inherited_claude.clone())
        );

        // Explicit empty instance CLAUDE_CONFIG_DIR clears inherited and falls back to <home>/.claude.
        let cleared = vec![("CLAUDE_CONFIG_DIR".into(), String::new())];
        assert_eq!(
            resolve_claude_config_dir_with_inherited(
                &cleared,
                Some(&inherited_claude_str),
                Some(&home),
                Some(&cwd),
            ),
            Some(home.join(".claude"))
        );
    }

    #[test]
    fn resolve_home_dir_falls_back_to_userprofile_when_home_empty() {
        let env = vec![
            ("HOME".into(), String::new()),
            ("USERPROFILE".into(), r"C:\Users\Alice".into()),
        ];
        assert_eq!(
            resolve_home_dir(&env),
            Some(PathBuf::from(r"C:\Users\Alice"))
        );
    }

    #[test]
    fn cli_overrides_expands_instance_config_dir_and_leaves_unset_inherited_untouched() {
        let home = test_abs_path("/users/alice", r"C:\Users\alice");
        let expected_tilde = home.join(".claude-alt").to_string_lossy().into_owned();
        let opts_tilde = LaunchOptions {
            env: vec![
                ("HOME".into(), home.to_string_lossy().into_owned()),
                ("CLAUDE_CONFIG_DIR".into(), "~/.claude-alt".into()),
            ],
            ..LaunchOptions::default()
        };
        let overrides = opts_tilde.cli_overrides();
        assert!(
            overrides
                .iter()
                .any(|(k, v)| k == "CLAUDE_CONFIG_DIR" && v == &expected_tilde),
            "{overrides:?}"
        );

        let win_home = test_abs_path("/users/win", r"C:\Users\win");
        let expected_win = win_home.join(".claude-win").to_string_lossy().into_owned();
        let opts_backslash = LaunchOptions {
            env: vec![
                ("HOME".into(), String::new()),
                (
                    "USERPROFILE".into(),
                    win_home.to_string_lossy().into_owned(),
                ),
                ("CLAUDE_CONFIG_DIR".into(), r"~\.claude-win".into()),
            ],
            ..LaunchOptions::default()
        };
        let overrides = opts_backslash.cli_overrides();
        assert!(
            overrides
                .iter()
                .any(|(k, v)| k == "CLAUDE_CONFIG_DIR" && v == &expected_win),
            "{overrides:?}"
        );

        // Without an instance-configured CLAUDE_CONFIG_DIR, cli_overrides does not inject or
        // rewrite any inherited host CLAUDE_CONFIG_DIR.
        let opts_inherited = LaunchOptions::default();
        assert!(
            !opts_inherited
                .cli_overrides()
                .iter()
                .any(|(k, _)| k == "CLAUDE_CONFIG_DIR")
        );
    }
}
