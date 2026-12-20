//! Argument parsing for `goat2 board status|watch|wake <board_id>`.

use super::{CliCommand, ParseError, flag_name_only, require_non_empty};

/// Subcommands for `goat2 board`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardCommand {
    Status {
        board_id: String,
        machine: Option<String>,
    },
    Watch {
        board_id: String,
        machine: Option<String>,
        after_seq: Option<u64>,
        timeout_secs: Option<u64>,
    },
    Wake {
        board_id: String,
        member: Option<String>,
        urgent: bool,
        machine: Option<String>,
    },
}

const USAGE: &str = "usage: goat2 board <status|watch|wake> <board_id> [options]";
const STATUS_USAGE: &str = "usage: goat2 board status <board_id> [--machine <node_id_or_name>]";
const WATCH_USAGE: &str = "usage: goat2 board watch <board_id> [--machine <node_id_or_name>] [--after-seq <n>] [--timeout <secs>]";
const WAKE_USAGE: &str = "usage: goat2 board wake <board_id> [--member <id_or_alias>] [--urgent] [--machine <node_id_or_name>]";

pub(super) fn parse_board(tail: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = tail.split_first() else {
        return Err(ParseError::new("invalid_arguments", USAGE, json));
    };
    match sub.as_str() {
        "status" => parse_board_status(rest, json),
        "watch" => parse_board_watch(rest, json),
        "wake" => parse_board_wake(rest, json),
        other => Err(ParseError::new(
            "unknown_command",
            format!("unknown board subcommand '{other}'; {USAGE}"),
            json,
        )),
    }
}

fn validate_board_id(raw: &str, json: bool) -> Result<String, ParseError> {
    let id = require_non_empty(raw, "board_id", json)?;
    if !id.starts_with(goat2_contracts::BOARD_ID_PREFIX)
        || id.len() <= goat2_contracts::BOARD_ID_PREFIX.len()
    {
        return Err(ParseError::new(
            "invalid_arguments",
            "board_id must start with 'brd_'",
            json,
        ));
    }
    Ok(id)
}

fn parse_board_status(tail: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut board_id: Option<String> = None;
    let mut machine: Option<String> = None;
    let mut idx = 0;

    while idx < tail.len() {
        let arg = &tail[idx];
        match arg.as_str() {
            "--machine" => {
                idx += 1;
                let Some(val) = tail.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--machine requires a node id or name",
                        json,
                    ));
                };
                machine = Some(require_non_empty(val, "machine", json)?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--machine=") {
                    machine = Some(require_non_empty(val, "machine", json)?);
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option: {}", flag_name_only(other)),
                        json,
                    ));
                } else if board_id.is_none() {
                    board_id = Some(validate_board_id(other, json)?);
                } else {
                    return Err(ParseError::new("invalid_arguments", STATUS_USAGE, json));
                }
                idx += 1;
            }
        }
    }

    let Some(board_id) = board_id else {
        return Err(ParseError::new("invalid_arguments", STATUS_USAGE, json));
    };

    Ok(CliCommand::Board(BoardCommand::Status {
        board_id,
        machine,
    }))
}

fn parse_board_watch(tail: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut board_id: Option<String> = None;
    let mut machine: Option<String> = None;
    let mut after_seq: Option<u64> = None;
    let mut timeout_secs: Option<u64> = None;
    let mut idx = 0;

    while idx < tail.len() {
        let arg = &tail[idx];
        match arg.as_str() {
            "--machine" => {
                idx += 1;
                let Some(val) = tail.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--machine requires a node id or name",
                        json,
                    ));
                };
                machine = Some(require_non_empty(val, "machine", json)?);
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
            other => {
                if let Some(val) = other.strip_prefix("--machine=") {
                    machine = Some(require_non_empty(val, "machine", json)?);
                } else if let Some(val) = other.strip_prefix("--after-seq=") {
                    after_seq = Some(parse_u64(val, "--after-seq", json)?);
                } else if let Some(val) = other.strip_prefix("--timeout=") {
                    timeout_secs = Some(parse_positive_u64(val, "--timeout", json)?);
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option: {}", flag_name_only(other)),
                        json,
                    ));
                } else if board_id.is_none() {
                    board_id = Some(validate_board_id(other, json)?);
                } else {
                    return Err(ParseError::new("invalid_arguments", WATCH_USAGE, json));
                }
                idx += 1;
            }
        }
    }

    let Some(board_id) = board_id else {
        return Err(ParseError::new("invalid_arguments", WATCH_USAGE, json));
    };

    Ok(CliCommand::Board(BoardCommand::Watch {
        board_id,
        machine,
        after_seq,
        timeout_secs,
    }))
}

fn parse_board_wake(tail: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut board_id: Option<String> = None;
    let mut member: Option<String> = None;
    let mut urgent = false;
    let mut machine: Option<String> = None;
    let mut idx = 0;

    while idx < tail.len() {
        let arg = &tail[idx];
        match arg.as_str() {
            "--urgent" => {
                urgent = true;
                idx += 1;
            }
            "--member" => {
                idx += 1;
                let Some(val) = tail.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--member requires a member id, @alias, or thread id",
                        json,
                    ));
                };
                member = Some(require_non_empty(val, "member", json)?);
                idx += 1;
            }
            "--machine" => {
                idx += 1;
                let Some(val) = tail.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--machine requires a node id or name",
                        json,
                    ));
                };
                machine = Some(require_non_empty(val, "machine", json)?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--member=") {
                    member = Some(require_non_empty(val, "member", json)?);
                } else if let Some(val) = other.strip_prefix("--machine=") {
                    machine = Some(require_non_empty(val, "machine", json)?);
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option: {}", flag_name_only(other)),
                        json,
                    ));
                } else if board_id.is_none() {
                    board_id = Some(validate_board_id(other, json)?);
                } else {
                    return Err(ParseError::new("invalid_arguments", WAKE_USAGE, json));
                }
                idx += 1;
            }
        }
    }

    let Some(board_id) = board_id else {
        return Err(ParseError::new("invalid_arguments", WAKE_USAGE, json));
    };

    Ok(CliCommand::Board(BoardCommand::Wake {
        board_id,
        member,
        urgent,
        machine,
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
