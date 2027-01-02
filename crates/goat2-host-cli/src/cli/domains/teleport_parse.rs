//! Argument parsers for `goat2 thread teleport` and `goat2 thread move`.

use goat2_host_worktree::carry::teleport::{
    DEFAULT_GRACE_SHUTDOWN_SECS, MAX_GRACE_SHUTDOWN_SECS, MIN_GRACE_SHUTDOWN_SECS,
};

use crate::cli::args::ParseError;

const TELEPORT_USAGE: &str = "usage: goat2 thread teleport <thread_id> (--to <target_node_id> [--source <source_node_id>] [--continue-with <note>] [--grace-secs <secs>] [--confirm] | --resume [--grace-secs <secs>] | --status | --reconcile-confirmed <dest_thread_id> | --reconcile-absent <note> | --reopen <note>)";
const MOVE_USAGE: &str = "usage: goat2 thread move <thread_id> (--project <project_id> | --clear-project) [--machine <node_id>]";

/// Action selected for `goat2 thread teleport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadTeleportAction {
    Execute {
        target_node_id: String,
        source_node_id: Option<String>,
        continue_with: Option<String>,
        grace_shutdown_secs: u64,
        confirm: bool,
    },
    Resume {
        grace_shutdown_secs: u64,
    },
    Status,
    ReconcileConfirmed {
        destination_thread_id: String,
    },
    ReconcileAbsent {
        operator_note: String,
    },
    Reopen {
        operator_note: String,
    },
}

/// Parsed arguments for `goat2 thread teleport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadTeleportArgs {
    pub thread_id: String,
    pub action: ThreadTeleportAction,
}

/// Parsed arguments for `goat2 thread move`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadMoveArgs {
    pub thread_id: String,
    /// `Some(project_id)` moves into that project; `None` clears the project assignment.
    pub project_id: Option<String>,
    pub machine_node_id: Option<String>,
}

fn require_value<'a>(
    flag: &str,
    inline: Option<&'a str>,
    iter: &mut std::slice::Iter<'a, String>,
    json: bool,
) -> Result<String, ParseError> {
    inline
        .map(str::to_owned)
        .or_else(|| iter.next().cloned())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            ParseError::new(
                "invalid_arguments",
                format!("{flag} requires a non-empty value"),
                json,
            )
        })
}

pub fn parse_teleport(tail: &[String], json: bool) -> Result<ThreadTeleportArgs, ParseError> {
    let usage = || ParseError::new("invalid_arguments", TELEPORT_USAGE, json);
    let mut thread_id: Option<String> = None;
    let mut target_node_id: Option<String> = None;
    let mut source_node_id: Option<String> = None;
    let mut continue_with: Option<String> = None;
    let mut grace_shutdown_secs: u64 = DEFAULT_GRACE_SHUTDOWN_SECS;
    let mut confirm = false;
    let mut resume = false;
    let mut status = false;
    let mut reconcile_confirmed: Option<String> = None;
    let mut reconcile_absent: Option<String> = None;
    let mut reopen: Option<String> = None;

    let mut iter = tail.iter();
    while let Some(arg) = iter.next() {
        if !arg.starts_with('-') {
            if thread_id.is_some() || arg.trim().is_empty() {
                return Err(usage());
            }
            thread_id = Some(arg.clone());
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v)),
            None => (arg.as_str(), None),
        };
        match flag {
            "--confirm" => {
                if inline.is_some() {
                    return Err(usage());
                }
                confirm = true;
            }
            "--resume" => {
                if inline.is_some() {
                    return Err(usage());
                }
                resume = true;
            }
            "--status" => {
                if inline.is_some() {
                    return Err(usage());
                }
                status = true;
            }
            "--to" => target_node_id = Some(require_value("--to", inline, &mut iter, json)?),
            "--source" => {
                source_node_id = Some(require_value("--source", inline, &mut iter, json)?);
            }
            "--continue-with" => {
                continue_with = Some(require_value("--continue-with", inline, &mut iter, json)?);
            }
            "--grace-secs" => {
                let raw = require_value("--grace-secs", inline, &mut iter, json)?;
                let parsed: u64 = raw.parse().map_err(|_| {
                    ParseError::new(
                        "invalid_arguments",
                        "--grace-secs must be a positive integer",
                        json,
                    )
                })?;
                if !(MIN_GRACE_SHUTDOWN_SECS..=MAX_GRACE_SHUTDOWN_SECS).contains(&parsed) {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!(
                            "--grace-secs must be between {MIN_GRACE_SHUTDOWN_SECS} and {MAX_GRACE_SHUTDOWN_SECS}"
                        ),
                        json,
                    ));
                }
                grace_shutdown_secs = parsed;
            }
            "--reconcile-confirmed" => {
                reconcile_confirmed = Some(require_value(
                    "--reconcile-confirmed",
                    inline,
                    &mut iter,
                    json,
                )?);
            }
            "--reconcile-absent" => {
                reconcile_absent = Some(require_value(
                    "--reconcile-absent",
                    inline,
                    &mut iter,
                    json,
                )?);
            }
            "--reopen" => {
                reopen = Some(require_value("--reopen", inline, &mut iter, json)?);
            }
            _ => {
                return Err(ParseError::new(
                    "invalid_arguments",
                    format!("unknown option for thread teleport: {flag}; {TELEPORT_USAGE}"),
                    json,
                ));
            }
        }
    }

    let thread_id = thread_id.ok_or_else(usage)?;
    let mode_count = usize::from(status)
        + usize::from(resume)
        + usize::from(reconcile_confirmed.is_some())
        + usize::from(reconcile_absent.is_some())
        + usize::from(reopen.is_some())
        + usize::from(target_node_id.is_some());
    if mode_count != 1 {
        return Err(usage());
    }
    let action = if status {
        ThreadTeleportAction::Status
    } else if resume {
        ThreadTeleportAction::Resume {
            grace_shutdown_secs,
        }
    } else if let Some(destination_thread_id) = reconcile_confirmed {
        ThreadTeleportAction::ReconcileConfirmed {
            destination_thread_id,
        }
    } else if let Some(operator_note) = reconcile_absent {
        ThreadTeleportAction::ReconcileAbsent { operator_note }
    } else if let Some(operator_note) = reopen {
        ThreadTeleportAction::Reopen { operator_note }
    } else {
        ThreadTeleportAction::Execute {
            target_node_id: target_node_id.ok_or_else(usage)?,
            source_node_id,
            continue_with,
            grace_shutdown_secs,
            confirm,
        }
    };
    Ok(ThreadTeleportArgs { thread_id, action })
}

pub fn parse_move(tail: &[String], json: bool) -> Result<ThreadMoveArgs, ParseError> {
    let usage = || ParseError::new("invalid_arguments", MOVE_USAGE, json);
    let mut thread_id: Option<String> = None;
    let mut project_id: Option<String> = None;
    let mut clear_project = false;
    let mut machine_node_id: Option<String> = None;

    let mut iter = tail.iter();
    while let Some(arg) = iter.next() {
        if !arg.starts_with('-') {
            if thread_id.is_some() || arg.trim().is_empty() {
                return Err(usage());
            }
            thread_id = Some(arg.clone());
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v)),
            None => (arg.as_str(), None),
        };
        match flag {
            "--project" => {
                project_id = Some(require_value("--project", inline, &mut iter, json)?);
            }
            "--clear-project" => {
                if inline.is_some() {
                    return Err(usage());
                }
                clear_project = true;
            }
            "--machine" => {
                machine_node_id = Some(require_value("--machine", inline, &mut iter, json)?);
            }
            _ => {
                return Err(ParseError::new(
                    "invalid_arguments",
                    format!("unknown option for thread move: {flag}; {MOVE_USAGE}"),
                    json,
                ));
            }
        }
    }

    let thread_id = thread_id.ok_or_else(usage)?;
    if clear_project == project_id.is_some() {
        return Err(usage());
    }
    Ok(ThreadMoveArgs {
        thread_id,
        project_id,
        machine_node_id,
    })
}
