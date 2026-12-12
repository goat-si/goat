//! `goat2 connect` argument parsing: invite, join, login, redeem, logout, leave and revoke.

use super::*;

pub(super) fn parse_connect(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Ok(CliCommand::Connect(ConnectCommand::Status));
    };
    match sub.as_str() {
        "status" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 connect status",
                    json,
                ));
            }
            Ok(CliCommand::Connect(ConnectCommand::Status))
        }
        "invite" => parse_connect_invite(rest, json),
        "join" => parse_connect_join(rest, json),
        "login" => parse_connect_login(rest, json),
        "logout" => parse_connect_logout(rest, json),
        "unbind" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 connect unbind",
                    json,
                ));
            }
            Ok(CliCommand::Connect(ConnectCommand::Unbind))
        }
        "leave" => parse_connect_leave(rest, json),
        "revoke" => parse_connect_revoke(rest, json),
        "redeem" => parse_connect_redeem(rest, json),
        "join-qr" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 connect join-qr",
                    json,
                ));
            }
            Ok(CliCommand::Connect(ConnectCommand::JoinQr))
        }
        other if other.starts_with('-') => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown option for connect: {other}"),
            json,
        )),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!(
                "unknown connect subcommand '{other}'; expected status, invite, join, join-qr, login, logout, unbind, leave, revoke, or redeem"
            ),
            json,
        )),
    }
}

pub(super) fn parse_ttl_secs(raw: &str, json: bool) -> Result<u64, ParseError> {
    let ttl: u64 = raw.parse().map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            format!(
                "invalid --ttl value; expected an integer between {MIN_INVITE_TTL_SECS} and {MAX_INVITE_TTL_SECS}"
            ),
            json,
        )
    })?;
    if !(MIN_INVITE_TTL_SECS..=MAX_INVITE_TTL_SECS).contains(&ttl) {
        return Err(ParseError::new(
            "invalid_arguments",
            format!(
                "--ttl must be between {MIN_INVITE_TTL_SECS} and {MAX_INVITE_TTL_SECS} seconds"
            ),
            json,
        ));
    }
    Ok(ttl)
}

pub(super) fn parse_connect_invite(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut ttl_secs = DEFAULT_INVITE_TTL_SECS;
    let mut ttl_explicit = false;
    let mut phone = false;
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--phone" => {
                phone = true;
                idx += 1;
            }
            "--ttl" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--ttl requires a number of seconds",
                        json,
                    ));
                };
                ttl_secs = parse_ttl_secs(val, json)?;
                ttl_explicit = true;
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--ttl=") {
                    ttl_secs = parse_ttl_secs(val, json)?;
                    ttl_explicit = true;
                    idx += 1;
                } else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "usage: goat2 connect invite [--ttl <seconds>] [--phone]",
                        json,
                    ));
                }
            }
        }
    }
    if phone && ttl_explicit {
        return Err(ParseError::new(
            "invalid_arguments",
            "--ttl cannot be combined with --phone (phone pairing invites use a host-managed TTL)",
            json,
        ));
    }
    Ok(CliCommand::Connect(ConnectCommand::Invite {
        ttl_secs,
        phone,
    }))
}

pub(super) fn parse_connect_join(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut token: Option<String> = None;
    let mut name: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--name" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--name requires a value",
                        json,
                    ));
                };
                name = Some(validate_machine_name(val, json)?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--name=") {
                    name = Some(validate_machine_name(val, json)?);
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for connect join: {other}"),
                        json,
                    ));
                } else {
                    if token.is_some() {
                        // Never echo extra positional tokens in parse errors.
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "usage: goat2 connect join <token_or_code> [--name <name>]",
                            json,
                        ));
                    }
                    // Validate without echoing the raw secret token.
                    validate_join_token(other)
                        .map_err(|msg| ParseError::new("invalid_join_token", msg, json))?;
                    token = Some(other.to_owned());
                }
                idx += 1;
            }
        }
    }
    let Some(token) = token else {
        return Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 connect join <token_or_code> [--name <name>]",
            json,
        ));
    };
    Ok(CliCommand::Connect(ConnectCommand::Join { token, name }))
}

pub(super) fn parse_provider_arg(raw: &str, json: bool) -> Result<AccountProvider, ParseError> {
    raw.parse::<AccountProvider>()
        .map_err(|msg| ParseError::new("invalid_provider", msg, json))
}

pub(super) fn parse_connect_login(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut provider = AccountProvider::Google;
    let mut login_url: Option<String> = None;
    let mut wait = true;
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--no-wait" => {
                wait = false;
                idx += 1;
            }
            "--wait" => {
                wait = true;
                idx += 1;
            }
            "--provider" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--provider requires one of: google, github, apple",
                        json,
                    ));
                };
                provider = parse_provider_arg(val, json)?;
                idx += 1;
            }
            "--login-url" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--login-url requires a URL",
                        json,
                    ));
                };
                login_url = Some(
                    validate_login_url(val)
                        .map_err(|msg| ParseError::new("invalid_login_url", msg, json))?,
                );
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--provider=") {
                    provider = parse_provider_arg(val, json)?;
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--login-url=") {
                    login_url = Some(
                        validate_login_url(val)
                            .map_err(|msg| ParseError::new("invalid_login_url", msg, json))?,
                    );
                    idx += 1;
                } else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "usage: goat2 connect login [--provider google|github|apple] [--login-url <url>] [--no-wait]",
                        json,
                    ));
                }
            }
        }
    }
    Ok(CliCommand::Connect(ConnectCommand::Login {
        provider,
        login_url,
        wait,
    }))
}

pub(super) fn parse_connect_redeem(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut code: Option<String> = None;
    let mut login_url: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--login-url" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--login-url requires a URL",
                        json,
                    ));
                };
                login_url = Some(
                    validate_login_url(val)
                        .map_err(|msg| ParseError::new("invalid_login_url", msg, json))?,
                );
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--login-url=") {
                    login_url = Some(
                        validate_login_url(val)
                            .map_err(|msg| ParseError::new("invalid_login_url", msg, json))?,
                    );
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for connect redeem: {other}"),
                        json,
                    ));
                } else {
                    if code.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "usage: goat2 connect redeem <GOAT-XXXX-XXXX> [--login-url <url>]",
                            json,
                        ));
                    }
                    let Some(normalized) = goat2_contracts::normalize_early_access_code(other)
                    else {
                        // Never echo raw invite code input in parse errors.
                        return Err(ParseError::new(
                            "invalid_early_access_code",
                            "invalid early-access invite code; expected GOAT-XXXX-XXXX",
                            json,
                        ));
                    };
                    code = Some(normalized);
                }
                idx += 1;
            }
        }
    }
    let Some(code) = code else {
        return Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 connect redeem <GOAT-XXXX-XXXX> [--login-url <url>]",
            json,
        ));
    };
    Ok(CliCommand::Connect(ConnectCommand::Redeem {
        code,
        login_url,
    }))
}

pub(super) fn parse_connect_logout(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut delete_account = false;
    let mut confirm_delete = false;
    for arg in args {
        match arg.as_str() {
            "--delete-account" => delete_account = true,
            "--confirm-delete" => confirm_delete = true,
            _ => {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 connect logout [--delete-account [--confirm-delete]]",
                    json,
                ));
            }
        }
    }
    if confirm_delete && !delete_account {
        return Err(ParseError::new(
            "invalid_arguments",
            "--confirm-delete is only valid with --delete-account",
            json,
        ));
    }
    Ok(CliCommand::Connect(ConnectCommand::Logout {
        delete_account,
        confirm_delete,
    }))
}

pub(super) fn parse_connect_leave(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut force = false;
    for arg in args {
        if arg == "--force" {
            force = true;
        } else {
            return Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 connect leave [--force]",
                json,
            ));
        }
    }
    Ok(CliCommand::Connect(ConnectCommand::Leave { force }))
}

pub(super) fn parse_connect_revoke(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut target_id: Option<String> = None;
    let mut compromised = false;
    for arg in args {
        if arg == "--compromised" {
            compromised = true;
        } else if arg.starts_with('-') {
            return Err(ParseError::new(
                "invalid_arguments",
                format!("unknown option for connect revoke: {arg}"),
                json,
            ));
        } else if target_id.is_none() {
            let valid = validate_target_id(arg)
                .map_err(|msg| ParseError::new("invalid_target_id", msg, json))?;
            target_id = Some(valid);
        } else {
            return Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 connect revoke <target_id> [--compromised]",
                json,
            ));
        }
    }
    let Some(target_id) = target_id else {
        return Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 connect revoke <target_id> [--compromised]",
            json,
        ));
    };
    Ok(CliCommand::Connect(ConnectCommand::Revoke {
        target_id,
        compromised,
    }))
}
