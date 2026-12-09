//! \`goat2 repl\` argument parsing.

use super::*;

pub(super) fn repl_usage_error(message: impl Into<String>, json: bool) -> ParseError {
    ParseError::with_exit_code(
        "invalid_arguments",
        message,
        json,
        super::super::domains::repl_cmd::EXIT_REPL_USAGE_OR_HOST,
    )
}

pub(super) fn validate_repl_id(flag: &str, raw: &str, json: bool) -> Result<String, ParseError> {
    let valid = !raw.is_empty()
        && raw.len() <= 128
        && !raw.contains("..")
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
    if !valid {
        return Err(repl_usage_error(
            format!("{flag} must contain 1..=128 ASCII letters, digits, '-', '_', '.', or ':'"),
            json,
        ));
    }
    Ok(raw.to_owned())
}

pub(super) fn parse_repl_timeout_ms(raw: &str, json: bool) -> Result<u32, ParseError> {
    let min = super::super::domains::repl_cmd::MIN_REPL_TIMEOUT_MS;
    let max = super::super::domains::repl_cmd::MAX_REPL_TIMEOUT_MS;
    let ms = raw.parse::<u32>().map_err(|_| {
        repl_usage_error(
            format!("--timeout must be an integer between {min} and {max} ms"),
            json,
        )
    })?;
    if !(min..=max).contains(&ms) {
        return Err(repl_usage_error(
            format!("--timeout must be between {min} and {max} ms"),
            json,
        ));
    }
    Ok(ms)
}

pub(super) fn parse_repl(
    args: &[String],
    after_dd: Option<&[String]>,
    json: bool,
) -> Result<CliCommand, ParseError> {
    if after_dd.is_none() && args.len() == 1 && args[0] == "guide" {
        return Ok(CliCommand::Repl(ReplCommand::Guide));
    }

    let mut source: Option<ReplSource> = None;
    let mut thread_id: Option<String> = None;
    let mut session_id: Option<String> = None;
    let mut timeout_ms: Option<u32> = None;
    let mut reset = false;
    let mut idx = 0;

    let set_source = |slot: &mut Option<ReplSource>, next: ReplSource| -> Result<(), ParseError> {
        if slot.is_some() {
            return Err(repl_usage_error(
                "pass only one code source: inline \"<code>\", --file <path>, or - (stdin)",
                json,
            ));
        }
        *slot = Some(next);
        Ok(())
    };

    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "guide"
                if source.is_none()
                    && thread_id.is_none()
                    && session_id.is_none()
                    && timeout_ms.is_none()
                    && !reset
                    && after_dd.is_none() =>
            {
                return Err(repl_usage_error("usage: goat2 repl guide [--json]", json));
            }
            "-" => {
                set_source(&mut source, ReplSource::Stdin)?;
                idx += 1;
            }
            "--file" | "-f" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(repl_usage_error("--file requires a path", json));
                };
                if val.is_empty() || val.contains('\0') {
                    return Err(repl_usage_error(
                        "--file must be a non-empty path without NUL bytes",
                        json,
                    ));
                }
                set_source(&mut source, ReplSource::File(PathBuf::from(val)))?;
                idx += 1;
            }
            "--thread" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(repl_usage_error("--thread requires a thread id", json));
                };
                if thread_id.is_some() {
                    return Err(repl_usage_error(
                        "--thread may only be specified once",
                        json,
                    ));
                }
                thread_id = Some(validate_repl_id("--thread", val, json)?);
                idx += 1;
            }
            "--session" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(repl_usage_error("--session requires a session id", json));
                };
                if session_id.is_some() {
                    return Err(repl_usage_error(
                        "--session may only be specified once",
                        json,
                    ));
                }
                session_id = Some(validate_repl_id("--session", val, json)?);
                idx += 1;
            }
            "--timeout" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(repl_usage_error("--timeout requires milliseconds", json));
                };
                if timeout_ms.is_some() {
                    return Err(repl_usage_error(
                        "--timeout may only be specified once",
                        json,
                    ));
                }
                timeout_ms = Some(parse_repl_timeout_ms(val, json)?);
                idx += 1;
            }
            "--reset" => {
                reset = true;
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--file=") {
                    if val.is_empty() || val.contains('\0') {
                        return Err(repl_usage_error(
                            "--file must be a non-empty path without NUL bytes",
                            json,
                        ));
                    }
                    set_source(&mut source, ReplSource::File(PathBuf::from(val)))?;
                } else if let Some(val) = other.strip_prefix("--thread=") {
                    if thread_id.is_some() {
                        return Err(repl_usage_error(
                            "--thread may only be specified once",
                            json,
                        ));
                    }
                    thread_id = Some(validate_repl_id("--thread", val, json)?);
                } else if let Some(val) = other.strip_prefix("--session=") {
                    if session_id.is_some() {
                        return Err(repl_usage_error(
                            "--session may only be specified once",
                            json,
                        ));
                    }
                    session_id = Some(validate_repl_id("--session", val, json)?);
                } else if let Some(val) = other.strip_prefix("--timeout=") {
                    if timeout_ms.is_some() {
                        return Err(repl_usage_error(
                            "--timeout may only be specified once",
                            json,
                        ));
                    }
                    timeout_ms = Some(parse_repl_timeout_ms(val, json)?);
                } else if other.starts_with('-') {
                    return Err(repl_usage_error(
                        format!("unknown option for repl: {}", flag_name_only(other)),
                        json,
                    ));
                } else {
                    set_source(&mut source, ReplSource::Inline(other.to_owned()))?;
                }
                idx += 1;
            }
        }
    }

    if let Some(trailing) = after_dd {
        if trailing.len() > 1 {
            return Err(repl_usage_error(
                "pass a single inline code argument after `--`",
                json,
            ));
        }
        if let Some(code) = trailing.first() {
            if code == "-" {
                set_source(&mut source, ReplSource::Stdin)?;
            } else {
                set_source(&mut source, ReplSource::Inline(code.clone()))?;
            }
        }
    }

    if thread_id.is_some() && session_id.is_some() {
        return Err(repl_usage_error(
            "pass either --thread or --session, not both",
            json,
        ));
    }
    if thread_id
        .as_deref()
        .is_some_and(|tid| tid.starts_with("repl-session:"))
    {
        return Err(repl_usage_error(
            "--thread cannot use the reserved 'repl-session:' namespace prefix",
            json,
        ));
    }

    let Some(source) = source else {
        return Err(repl_usage_error(
            "usage: goat2 repl (\"<code>\" | --file <path> | - | guide) [--thread <id> | --session <id>] [--timeout <ms>] [--reset] [--json]",
            json,
        ));
    };

    Ok(CliCommand::Repl(ReplCommand::Run {
        source,
        thread_id,
        session_id,
        timeout_ms,
        reset,
    }))
}
