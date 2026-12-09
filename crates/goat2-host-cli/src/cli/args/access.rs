//! \`goat2 ssh\`, \`channel\` and \`auth\` argument parsing.

use super::*;

pub(super) fn parse_ssh(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "ssh requires a subcommand: list | status | hosts | add | forget",
            json,
        ));
    };
    match sub.as_str() {
        "list" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 ssh list",
                    json,
                ));
            }
            Ok(CliCommand::Ssh(SshCommand::List))
        }
        "status" => match rest {
            [] => Ok(CliCommand::Ssh(SshCommand::Status { host: None })),
            [host] => {
                reject_flag(host, json)?;
                let host = require_non_empty(host, "host", json)?;
                Ok(CliCommand::Ssh(SshCommand::Status { host: Some(host) }))
            }
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 ssh status [host]",
                json,
            )),
        },
        "hosts" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 ssh hosts",
                    json,
                ));
            }
            Ok(CliCommand::Ssh(SshCommand::Hosts))
        }
        "add" => parse_ssh_add(rest, json),
        "forget" => parse_single_name_arg(rest, "usage: goat2 ssh forget <alias>", "alias", json)
            .and_then(|alias| ssh_text(alias, "alias", 256, json))
            .map(|alias| CliCommand::Ssh(SshCommand::Forget { alias })),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!(
                "unknown ssh subcommand '{other}'; expected list, status, hosts, add or forget"
            ),
            json,
        )),
    }
}

pub(super) const SSH_ADD_USAGE: &str =
    "usage: goat2 ssh add <alias|user@host[:port]> [--user <user>] [--port <port>]";

/// A target, user or alias as `ssh_connect` takes it: 1..=max characters, no control character.
pub(super) fn ssh_text(
    value: String,
    label: &str,
    max: usize,
    json: bool,
) -> Result<String, ParseError> {
    if value.trim().is_empty() || value.chars().count() > max || value.chars().any(char::is_control)
    {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("{label} must be 1 to {max} characters without control characters"),
            json,
        ));
    }
    Ok(value)
}

pub(super) fn parse_ssh_add(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let usage = || ParseError::new("invalid_arguments", SSH_ADD_USAGE, json);
    let (mut target, mut user, mut port, mut trust) = (None, None, None, None);
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        let slot = match flag {
            "--user" => &mut user,
            "--port" => &mut port,
            "--trust" => &mut trust,
            _ if arg.starts_with('-') => {
                return Err(ParseError::new(
                    "invalid_arguments",
                    format!(
                        "unexpected option: {}; {SSH_ADD_USAGE}",
                        flag_name_only(arg)
                    ),
                    json,
                ));
            }
            _ => {
                if target.is_some() {
                    return Err(usage());
                }
                target = Some(ssh_text(arg.clone(), "target", 256, json)?);
                continue;
            }
        };
        let value = match inline {
            Some(value) => value,
            None => iter
                .next()
                .filter(|v| !v.starts_with('-'))
                .cloned()
                .ok_or_else(usage)?,
        };
        if slot.replace(value).is_some() {
            return Err(ParseError::new(
                "invalid_arguments",
                format!("{flag} given more than once"),
                json,
            ));
        }
    }
    let target = target.ok_or_else(usage)?;
    let user = user.map(|u| ssh_text(u, "--user", 64, json)).transpose()?;
    let port = port
        .map(|p| match p.parse::<u16>() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err(ParseError::new(
                "invalid_arguments",
                "--port must be 1 to 65535",
                json,
            )),
        })
        .transpose()?;
    let trust = trust
        .map(|t| {
            let ok = (16..=128).contains(&t.len())
                && t.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
            if ok {
                Ok(t)
            } else {
                Err(ParseError::new(
                    "invalid_arguments",
                    "--trust takes the trustToken a needs_trust result printed",
                    json,
                ))
            }
        })
        .transpose()?;
    Ok(CliCommand::Ssh(SshCommand::Add {
        target,
        user,
        port,
        trust,
    }))
}

pub(super) fn parse_channel(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "channel requires a subcommand: list | status",
            json,
        ));
    };
    match sub.as_str() {
        "list" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 channel list",
                    json,
                ));
            }
            Ok(CliCommand::Channel(ChannelCommand::List))
        }
        "status" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 channel status",
                    json,
                ));
            }
            Ok(CliCommand::Channel(ChannelCommand::Status))
        }
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown channel subcommand '{other}'; expected list or status"),
            json,
        )),
    }
}

pub(super) fn parse_auth(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "auth requires a subcommand: client",
            json,
        ));
    };
    match sub.as_str() {
        "client" => parse_auth_client(rest, json),
        other if other.starts_with('-') => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown option for auth: {}", flag_name_only(other)),
            json,
        )),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown auth subcommand '{other}'; expected client"),
            json,
        )),
    }
}

pub(super) fn parse_auth_client(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "auth client requires a subcommand: create | list | revoke",
            json,
        ));
    };
    match sub.as_str() {
        "create" => parse_auth_client_create(rest, json),
        "list" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 auth client list",
                    json,
                ));
            }
            Ok(CliCommand::Auth(AuthCommand::Client(
                AuthClientCommand::List,
            )))
        }
        "revoke" => parse_single_name_arg(
            rest,
            "usage: goat2 auth client revoke <id>",
            "client token id",
            json,
        )
        .map(|id| CliCommand::Auth(AuthCommand::Client(AuthClientCommand::Revoke { id }))),
        other if other.starts_with('-') => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown option for auth client: {}", flag_name_only(other)),
            json,
        )),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown auth client subcommand '{other}'; expected create, list, or revoke"),
            json,
        )),
    }
}

pub(super) fn parse_auth_client_create(
    args: &[String],
    json: bool,
) -> Result<CliCommand, ParseError> {
    let mut label_flag: Option<String> = None;
    let mut name_flag: Option<String> = None;
    let mut mode_flag: Option<ClientTokenMode> = None;
    let mut ceiling_flag: Option<ClientTokenMode> = None;
    let mut scopes: Vec<String> = Vec::new();
    let mut ttl_secs: Option<u64> = None;
    let mut token_only = false;

    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--token-only" => {
                token_only = true;
                idx += 1;
            }
            "--label" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--label requires a value",
                        json,
                    ));
                };
                if label_flag.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--label may only be specified once",
                        json,
                    ));
                }
                label_flag = Some(require_non_empty(val, "client token label", json)?);
                idx += 1;
            }
            "--name" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--name requires a value",
                        json,
                    ));
                };
                if name_flag.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--name may only be specified once",
                        json,
                    ));
                }
                name_flag = Some(require_non_empty(val, "client token label", json)?);
                idx += 1;
            }
            "--mode" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--mode requires one of: read-only, approval-required, auto-accept-edits, auto, full-access",
                        json,
                    ));
                };
                if mode_flag.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--mode may only be specified once",
                        json,
                    ));
                }
                mode_flag = Some(parse_auth_client_mode(val, "--mode", json)?);
                idx += 1;
            }
            "--runtime-mode-ceiling" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--runtime-mode-ceiling requires one of: read-only, approval-required, auto-accept-edits, auto, full-access",
                        json,
                    ));
                };
                if ceiling_flag.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--runtime-mode-ceiling may only be specified once",
                        json,
                    ));
                }
                ceiling_flag = Some(parse_auth_client_mode(val, "--runtime-mode-ceiling", json)?);
                idx += 1;
            }
            "--scope" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--scope requires a scope value",
                        json,
                    ));
                };
                scopes.push(parse_auth_client_scope(val, json)?);
                idx += 1;
            }
            "--ttl" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--ttl requires a duration (e.g. 30s, 15m, 24h, 30d, 90d)",
                        json,
                    ));
                };
                if ttl_secs.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--ttl may only be specified once",
                        json,
                    ));
                }
                ttl_secs = Some(parse_client_token_ttl_secs(val, json)?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--label=") {
                    if label_flag.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--label may only be specified once",
                            json,
                        ));
                    }
                    label_flag = Some(require_non_empty(val, "client token label", json)?);
                } else if let Some(val) = other.strip_prefix("--name=") {
                    if name_flag.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--name may only be specified once",
                            json,
                        ));
                    }
                    name_flag = Some(require_non_empty(val, "client token label", json)?);
                } else if let Some(val) = other.strip_prefix("--mode=") {
                    if mode_flag.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--mode may only be specified once",
                            json,
                        ));
                    }
                    mode_flag = Some(parse_auth_client_mode(val, "--mode", json)?);
                } else if let Some(val) = other.strip_prefix("--runtime-mode-ceiling=") {
                    if ceiling_flag.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--runtime-mode-ceiling may only be specified once",
                            json,
                        ));
                    }
                    ceiling_flag =
                        Some(parse_auth_client_mode(val, "--runtime-mode-ceiling", json)?);
                } else if let Some(val) = other.strip_prefix("--scope=") {
                    scopes.push(parse_auth_client_scope(val, json)?);
                } else if let Some(val) = other.strip_prefix("--ttl=") {
                    if ttl_secs.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--ttl may only be specified once",
                            json,
                        ));
                    }
                    ttl_secs = Some(parse_client_token_ttl_secs(val, json)?);
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!(
                            "unknown option for auth client create: {}",
                            flag_name_only(other)
                        ),
                        json,
                    ));
                } else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "usage: goat2 auth client create --label <label> [--mode read-only|approval-required|auto-accept-edits|auto|full-access] [--scope <scope>...] [--ttl <duration>] [--token-only]",
                        json,
                    ));
                }
                idx += 1;
            }
        }
    }

    let label = match (label_flag, name_flag) {
        (Some(_), Some(_)) => {
            return Err(ParseError::new(
                "invalid_arguments",
                "specify either --label or --name, not both",
                json,
            ));
        }
        (Some(label), None) | (None, Some(label)) => label,
        (None, None) => {
            return Err(ParseError::new(
                "invalid_arguments",
                "auth client create requires --label <label>",
                json,
            ));
        }
    };

    let mode = match (mode_flag, ceiling_flag) {
        (Some(_), Some(_)) => {
            return Err(ParseError::new(
                "invalid_arguments",
                "specify either --mode or --runtime-mode-ceiling, not both",
                json,
            ));
        }
        (Some(mode), None) | (None, Some(mode)) => Some(mode),
        (None, None) => None,
    };

    if token_only && json {
        return Err(ParseError::new(
            "invalid_arguments",
            "cannot combine --token-only with --json",
            json,
        ));
    }

    Ok(CliCommand::Auth(AuthCommand::Client(
        AuthClientCommand::Create {
            label,
            mode,
            scopes: if scopes.is_empty() {
                None
            } else {
                Some(scopes)
            },
            ttl_secs,
            token_only,
        },
    )))
}

pub(super) fn parse_auth_client_mode(
    raw: &str,
    flag: &str,
    json: bool,
) -> Result<ClientTokenMode, ParseError> {
    ClientTokenMode::parse(raw).map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            format!(
                "invalid {flag} value '{}'; expected read-only, approval-required, auto-accept-edits, auto, or full-access",
                redact_client_tokens(raw.trim())
            ),
            json,
        )
    })
}

pub(super) fn parse_auth_client_scope(raw: &str, json: bool) -> Result<String, ParseError> {
    let trimmed = raw.trim();
    let allowed =
        trimmed == SCOPE_ORCHESTRATION_APPROVE || AUTH_STANDARD_CLIENT_SCOPES.contains(&trimmed);
    if !allowed {
        return Err(ParseError::new(
            "invalid_arguments",
            format!(
                "invalid --scope value '{}'; expected a valid client scope",
                redact_client_tokens(trimmed)
            ),
            json,
        ));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn parse_client_token_ttl_secs(raw: &str, json: bool) -> Result<u64, ParseError> {
    const MAX_TTL_SECS: u64 = 3650 * 86_400;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ParseError::new(
            "invalid_arguments",
            "invalid --ttl value; expected a positive duration such as 30s, 15m, 24h, 30d, or seconds",
            json,
        ));
    }
    let (num_str, multiplier): (&str, u64) = match trimmed.as_bytes().last().copied() {
        Some(b's') => (&trimmed[..trimmed.len() - 1], 1),
        Some(b'm') => (&trimmed[..trimmed.len() - 1], 60),
        Some(b'h') => (&trimmed[..trimmed.len() - 1], 3_600),
        Some(b'd') => (&trimmed[..trimmed.len() - 1], 86_400),
        Some(b) if b.is_ascii_digit() => (trimmed, 1),
        _ => {
            return Err(ParseError::new(
                "invalid_arguments",
                "invalid --ttl value; expected a positive duration such as 30s, 15m, 24h, 30d, or seconds",
                json,
            ));
        }
    };
    if num_str.is_empty() || !num_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ParseError::new(
            "invalid_arguments",
            "invalid --ttl value; expected a positive duration such as 30s, 15m, 24h, 30d, or seconds",
            json,
        ));
    }
    let count: u64 = num_str.parse().map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            "invalid --ttl value; duration is out of range",
            json,
        )
    })?;
    let secs = count.checked_mul(multiplier).ok_or_else(|| {
        ParseError::new(
            "invalid_arguments",
            "invalid --ttl value; duration is out of range",
            json,
        )
    })?;
    if secs == 0 {
        return Err(ParseError::new(
            "invalid_arguments",
            "--ttl must be greater than zero",
            json,
        ));
    }
    if secs > MAX_TTL_SECS {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("--ttl must be at most 3650d ({MAX_TTL_SECS} seconds)"),
            json,
        ));
    }
    Ok(secs)
}
