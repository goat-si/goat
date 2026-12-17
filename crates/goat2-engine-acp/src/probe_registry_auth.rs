use super::*;

/// v1 `AcpRegistryProbeAuthMethod`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeAuthMethod {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// ACP `type`: `agent` (default), `env_var` or `terminal`.
    pub kind: String,
    /// The login command a terminal method runs, for display.
    pub command: Option<String>,
    pub env_var_names: Vec<String>,
    pub link: Option<String>,
    /// Extra argv advertised by a `terminal` auth method (v1 `method.args`).
    pub terminal_args: Vec<String>,
    /// Extra environment advertised by a `terminal` auth method (v1 `method.env`).
    pub terminal_env: BTreeMap<String, String>,
}

/// v1 `shellDisplayToken`.
pub fn shell_display_token(token: &str) -> String {
    let safe = !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if safe {
        token.to_owned()
    } else {
        format!("'{}'", token.replace('\'', "'\\''"))
    }
}

/// v1 `normalizeAcpRegistryWebUrl` (probeHelpers.ts:18-22).
pub fn normalize_web_url(value: &str) -> Option<String> {
    if value.chars().count() > 2_048 {
        return None;
    }
    let url = reqwest::Url::parse(value).ok()?;
    matches!(url.scheme(), "https" | "http").then(|| url.as_str().to_owned())
}

/// v1 `terminalAuthCommand` (probe.ts:149-159).
fn terminal_auth_command(method: &Value, command: &str, args: &[String]) -> Option<String> {
    let mut parts: Vec<String> = method
        .get("env")
        .and_then(Value::as_object)
        .map(|env| {
            env.iter()
                .map(|(name, value)| {
                    format!(
                        "{name}={}",
                        shell_display_token(value.as_str().unwrap_or_default())
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    parts.push(shell_display_token(command));
    parts.extend(args.iter().map(|a| shell_display_token(a)));
    parts.extend(
        method
            .get("args")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(shell_display_token),
    );
    let display = parts.join(" ");
    (display.chars().count() <= MAX_COMMAND_LINE_LENGTH).then_some(display)
}

/// v1 `normalizeAcpRegistryAuthMethods` (probe.ts:161-202), on the raw `initialize` result.
pub fn normalize_auth_methods(
    initialize: Option<&Value>,
    spawn: Option<(&str, &[String])>,
) -> Vec<ProbeAuthMethod> {
    let mut normalized = Vec::new();
    for method in initialize
        .and_then(|init| init.get("authMethods"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = method
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| bounded_opaque_value(id, MAX_ID_LENGTH))
        else {
            continue;
        };
        let kind = method
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("agent")
            .to_owned();
        let env_var_names: Vec<String> = if kind == "env_var" {
            method
                .get("vars")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|var| var.get("name").and_then(Value::as_str))
                .filter_map(|name| bounded_opaque_value(name, MAX_ID_LENGTH))
                .take(16)
                .collect()
        } else {
            Vec::new()
        };
        let command = match spawn {
            Some((command, args)) if kind == "terminal" => {
                terminal_auth_command(method, command, args)
            }
            _ => None,
        };
        let (terminal_args, terminal_env) = if kind == "terminal" {
            let args = method
                .get("args")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let env = method
                .get("env")
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                        .collect()
                })
                .unwrap_or_default();
            (args, env)
        } else {
            (Vec::new(), BTreeMap::new())
        };
        let link = if kind == "env_var" {
            method
                .get("link")
                .and_then(Value::as_str)
                .filter(|l| !l.is_empty())
                .and_then(normalize_web_url)
        } else {
            None
        };
        let name = bounded_text(
            method
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            MAX_NAME_LENGTH,
        );
        normalized.push(ProbeAuthMethod {
            name: if name.is_empty() { id.clone() } else { name },
            id,
            description: method
                .get("description")
                .and_then(Value::as_str)
                .map(|d| bounded_text(d, MAX_DESCRIPTION_LENGTH))
                .filter(|d| !d.is_empty()),
            kind,
            command,
            env_var_names,
            link,
            terminal_args,
            terminal_env,
        });
        if normalized.len() == MAX_AUTH_METHODS {
            break;
        }
    }
    normalized
}
