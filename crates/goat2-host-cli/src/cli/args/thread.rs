//! Argument parsing for `goat2 wait <thread_id>` and `goat2 thread wait <thread_id>`.

use super::{CliCommand, ParseError, flag_name_only, require_non_empty};

/// Arguments for `goat2 wait` / `goat2 thread wait`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadWaitArgs {
    pub thread_id: String,
    pub timeout_secs: Option<u64>,
    pub after_seq: Option<u64>,
    pub stream: bool,
}

const USAGE: &str =
    "usage: goat2 [thread] wait <thread_id> [--timeout <secs>] [--after-seq <n>] [--stream]";

pub(super) fn parse_thread(tail: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = tail.split_first() else {
        return Err(ParseError::new("invalid_arguments", USAGE, json));
    };
    match sub.as_str() {
        "wait" => parse_wait(rest, json),
        other => Err(ParseError::new(
            "unknown_command",
            format!("unknown thread subcommand '{other}'; {USAGE}"),
            json,
        )),
    }
}

pub(super) fn parse_wait(tail: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut thread_id: Option<String> = None;
    let mut timeout_secs: Option<u64> = None;
    let mut after_seq: Option<u64> = None;
    let mut stream = false;
    let mut idx = 0;

    while idx < tail.len() {
        let arg = &tail[idx];
        match arg.as_str() {
            "--stream" => {
                stream = true;
                idx += 1;
            }
            "--timeout" => {
                idx += 1;
                let Some(val) = tail.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--timeout requires a positive number of seconds",
                        json,
                    ));
                };
                timeout_secs = Some(parse_positive_u64(val, "--timeout", json)?);
                idx += 1;
            }
            "--after-seq" => {
                idx += 1;
                let Some(val) = tail.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--after-seq requires a non-negative integer",
                        json,
                    ));
                };
                after_seq = Some(parse_u64(val, "--after-seq", json)?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--timeout=") {
                    timeout_secs = Some(parse_positive_u64(val, "--timeout", json)?);
                } else if let Some(val) = other.strip_prefix("--after-seq=") {
                    after_seq = Some(parse_u64(val, "--after-seq", json)?);
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option: {}", flag_name_only(other)),
                        json,
                    ));
                } else if thread_id.is_none() {
                    thread_id = Some(require_non_empty(other, "thread_id", json)?);
                } else {
                    return Err(ParseError::new("invalid_arguments", USAGE, json));
                }
                idx += 1;
            }
        }
    }

    let Some(thread_id) = thread_id else {
        return Err(ParseError::new("invalid_arguments", USAGE, json));
    };

    Ok(CliCommand::ThreadWait(ThreadWaitArgs {
        thread_id,
        timeout_secs,
        after_seq,
        stream,
    }))
}

fn parse_u64(raw: &str, flag: &str, json: bool) -> Result<u64, ParseError> {
    raw.parse::<u64>().map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            format!("{flag} must be a non-negative integer"),
            json,
        )
    })
}

fn parse_positive_u64(raw: &str, flag: &str, json: bool) -> Result<u64, ParseError> {
    let parsed = parse_u64(raw, flag, json)?;
    if parsed == 0 {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("{flag} must be greater than 0"),
            json,
        ));
    }
    Ok(parsed)
}
