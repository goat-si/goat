//! \`goat2 slot\` argument parsing and its value validators.

use super::*;

pub(super) fn parse_slot(
    args: &[String],
    after_dd: Option<&[String]>,
    json: bool,
) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "slot requires a subcommand: run",
            json,
        ));
    };
    if sub != "run" {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("unknown slot subcommand '{sub}'; expected run"),
            json,
        ));
    }

    let mut slot: Option<String> = None;
    let mut dir: Option<PathBuf> = None;
    let mut max_slots = super::super::slot::DEFAULT_MAX_SLOTS;
    let mut timeout_secs = super::super::slot::DEFAULT_TIMEOUT_SECS;
    let mut wait_secs = super::super::slot::DEFAULT_WAIT_SECS;
    let mut env: Vec<(String, String)> = Vec::new();
    let mut inline_command: Vec<String> = Vec::new();

    let mut idx = 0;
    while idx < rest.len() {
        let arg = &rest[idx];
        match arg.as_str() {
            "--slot" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--slot requires a slot name",
                        json,
                    ));
                };
                slot = Some(parse_slot_name(val, json)?);
                idx += 1;
            }
            "--dir" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--dir requires a directory path",
                        json,
                    ));
                };
                dir = Some(parse_slot_dir(val, json)?);
                idx += 1;
            }
            "--max-slots" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--max-slots requires a number between 1 and 64",
                        json,
                    ));
                };
                max_slots = parse_max_slots(val, json)?;
                idx += 1;
            }
            "--timeout-secs" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--timeout-secs requires a number between 1 and 86400",
                        json,
                    ));
                };
                timeout_secs = parse_timeout_secs(val, json)?;
                idx += 1;
            }
            "--wait-secs" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--wait-secs requires a number between 0 and 3600",
                        json,
                    ));
                };
                wait_secs = parse_wait_secs(val, json)?;
                idx += 1;
            }
            "--env" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--env requires a KEY=VALUE pair",
                        json,
                    ));
                };
                env.push(parse_env_pair(val, json)?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--slot=") {
                    slot = Some(parse_slot_name(val, json)?);
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--dir=") {
                    dir = Some(parse_slot_dir(val, json)?);
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--max-slots=") {
                    max_slots = parse_max_slots(val, json)?;
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--timeout-secs=") {
                    timeout_secs = parse_timeout_secs(val, json)?;
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--wait-secs=") {
                    wait_secs = parse_wait_secs(val, json)?;
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--env=") {
                    env.push(parse_env_pair(val, json)?);
                    idx += 1;
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for slot run: {other}"),
                        json,
                    ));
                } else if after_dd.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "unexpected positional argument before --; place the command after --",
                        json,
                    ));
                } else {
                    inline_command.extend_from_slice(&rest[idx..]);
                    break;
                }
            }
        }
    }

    let command: Vec<String> = match after_dd {
        Some(cmd) => cmd.to_vec(),
        None => inline_command,
    };

    if command.is_empty() || command[0].is_empty() {
        return Err(ParseError::new(
            "invalid_arguments",
            "slot run requires a command after --; usage: goat2 slot run [OPTIONS] -- <command> [args...]",
            json,
        ));
    }
    if command.iter().any(|part| part.contains('\0')) {
        return Err(ParseError::new(
            "invalid_arguments",
            "slot run command arguments must not contain NUL bytes",
            json,
        ));
    }

    Ok(CliCommand::SlotRun(SlotRunArgs {
        slot,
        dir,
        max_slots,
        timeout_secs,
        wait_secs,
        env,
        command,
    }))
}

pub(super) fn parse_slot_name(raw: &str, json: bool) -> Result<String, ParseError> {
    if !super::super::slot::validate_slot_name(raw) {
        return Err(ParseError::new(
            "invalid_slot_name",
            "invalid --slot name: must be 1-64 safe characters (A-Z, a-z, 0-9, '-', '_', '.') without '..' or path separators",
            json,
        ));
    }
    Ok(raw.to_owned())
}

pub(super) fn parse_slot_dir(raw: &str, json: bool) -> Result<PathBuf, ParseError> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(ParseError::new(
            "invalid_arguments",
            "--dir must be a non-empty path without NUL bytes",
            json,
        ));
    }
    Ok(PathBuf::from(raw))
}

pub(super) fn parse_max_slots(raw: &str, json: bool) -> Result<u32, ParseError> {
    let n = raw.parse::<u32>().map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            format!(
                "--max-slots must be an integer between 1 and {}",
                super::super::slot::MAX_SLOTS_LIMIT
            ),
            json,
        )
    })?;
    if !(1..=super::super::slot::MAX_SLOTS_LIMIT).contains(&n) {
        return Err(ParseError::new(
            "invalid_arguments",
            format!(
                "--max-slots must be between 1 and {}",
                super::super::slot::MAX_SLOTS_LIMIT
            ),
            json,
        ));
    }
    Ok(n)
}

pub(super) fn parse_timeout_secs(raw: &str, json: bool) -> Result<u64, ParseError> {
    let n = raw.parse::<u64>().map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            format!(
                "--timeout-secs must be an integer between 1 and {}",
                super::super::slot::MAX_TIMEOUT_SECS
            ),
            json,
        )
    })?;
    if !(1..=super::super::slot::MAX_TIMEOUT_SECS).contains(&n) {
        return Err(ParseError::new(
            "invalid_arguments",
            format!(
                "--timeout-secs must be between 1 and {}",
                super::super::slot::MAX_TIMEOUT_SECS
            ),
            json,
        ));
    }
    Ok(n)
}

pub(super) fn parse_wait_secs(raw: &str, json: bool) -> Result<u64, ParseError> {
    let n = raw.parse::<u64>().map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            format!(
                "--wait-secs must be an integer between 0 and {}",
                super::super::slot::MAX_WAIT_SECS
            ),
            json,
        )
    })?;
    if n > super::super::slot::MAX_WAIT_SECS {
        return Err(ParseError::new(
            "invalid_arguments",
            format!(
                "--wait-secs must be between 0 and {}",
                super::super::slot::MAX_WAIT_SECS
            ),
            json,
        ));
    }
    Ok(n)
}

pub(super) fn parse_env_pair(raw: &str, json: bool) -> Result<(String, String), ParseError> {
    // Never echo raw values in parse errors so secret environment values cannot leak.
    let Some((key, value)) = raw.split_once('=') else {
        return Err(ParseError::new(
            "invalid_arguments",
            "--env must be in KEY=VALUE format",
            json,
        ));
    };
    if !super::super::slot::validate_env_key(key) {
        return Err(ParseError::new(
            "invalid_arguments",
            "--env key must start with an ASCII letter or '_' and contain only ASCII letters, digits, or '_'",
            json,
        ));
    }
    if value.contains('\0') {
        return Err(ParseError::new(
            "invalid_arguments",
            "--env value must not contain NUL bytes",
            json,
        ));
    }
    Ok((key.to_owned(), value.to_owned()))
}
