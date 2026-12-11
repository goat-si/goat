use super::*;

/// Base-10 integer (optionally with a `k`/`K` or `m`/`M` multiplier suffix) in
/// `100_000..=1_000_000` with no sign or leading zeros.
pub(crate) fn valid_auto_compact_window(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('0') {
        return None;
    }
    let (digits, mult) = match trimmed.as_bytes().last().copied() {
        Some(b'k' | b'K') => (&trimmed[..trimmed.len() - 1], 1_000u64),
        Some(b'm' | b'M') => (&trimmed[..trimmed.len() - 1], 1_000_000u64),
        _ => (trimmed, 1u64),
    };
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(mult))
        .filter(|n| (100_000..=1_000_000).contains(n))
}

pub(super) fn resolve_path(cwd: &str, path: &str) -> PathBuf {
    let expanded = match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .map(|home| Path::new(&home).join(rest))
            .unwrap_or_else(|| PathBuf::from(path)),
        None => PathBuf::from(path),
    };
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

/// The effective `ENABLE_TOOL_SEARCH` (v1 resolveToolSearchOverride, ClaudeAdapterV2.ts:2352-2362):
/// the launch arguments' settings env, then local, project and user settings files (the Claude
/// home's `settings.json`), then the process environment.
pub(super) fn resolve_tool_search(
    launch_settings: &Map<String, Value>,
    cwd: &str,
    options: &LaunchOptions,
) -> Option<String> {
    let from = |settings: &Value| {
        settings
            .get("env")
            .and_then(|env| env.get("ENABLE_TOOL_SEARCH"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    if let Some(value) = from(&Value::Object(launch_settings.clone())) {
        return Some(value);
    }
    let launch_env = |name: &str| {
        options
            .env
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    let config_dir = launch_env("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude")));
    if let Some(config_dir) = config_dir {
        for file in crate::usage::settings_files(cwd, &config_dir) {
            let value = std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .and_then(|settings| from(&settings));
            if value.is_some() {
                return value;
            }
        }
    }
    launch_env("ENABLE_TOOL_SEARCH").or_else(|| std::env::var("ENABLE_TOOL_SEARCH").ok())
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
