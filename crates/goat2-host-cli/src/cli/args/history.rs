//! Parsing `goat2 doctor` and `goat2 import` (#5518).

use std::path::PathBuf;

use super::*;

const DOCTOR_USAGE: &str = "usage: goat2 doctor | goat2 doctor prompt-audit [--cwd <path>] [--dry-run | --apply [--plan-hash <hash>]] | goat2 doctor hook-footprint [--cwd <path>] | goat2 doctor --reindex-threads | goat2 doctor --storage [--dry-run] [--days <n>]";
const IMPORT_USAGE: &str = "usage: goat2 import goat1 [--from <dir>] [--dry-run]";

pub(super) fn parse_doctor(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    match args {
        [] => Ok(CliCommand::Doctor(DoctorCommand::Check)),
        [flag] if flag == "--reindex-threads" => {
            Ok(CliCommand::Doctor(DoctorCommand::ReindexThreads))
        }
        [name, rest @ ..] if name == "prompt-audit" => parse_prompt_audit(rest, json),
        [name, rest @ ..] if name == "hook-footprint" => audit(DoctorAudit::Hooks, rest, json),
        _ if args.iter().any(|a| a == "--storage") => parse_doctor_storage(args, json),
        _ => Err(ParseError::new("invalid_arguments", DOCTOR_USAGE, json)),
    }
}

fn audit(audit: DoctorAudit, args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let cwd = match args {
        [] => None,
        [flag, path] if flag == "--cwd" => Some(path.as_str()),
        [one] => Some(one.strip_prefix("--cwd=").unwrap_or_default()),
        _ => Some(""),
    };
    if cwd.is_some_and(|path| path.trim().is_empty()) {
        return Err(ParseError::new("invalid_arguments", DOCTOR_USAGE, json));
    }
    Ok(CliCommand::Doctor(DoctorCommand::Audit {
        audit,
        cwd: cwd.map(PathBuf::from),
    }))
}

fn parse_prompt_audit(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let invalid = || ParseError::new("invalid_arguments", DOCTOR_USAGE, json);
    let mut cwd: Option<PathBuf> = None;
    let mut plan_hash: Option<String> = None;
    let mut dry_run = false;
    let mut apply = false;
    let mut prune_stale = false;
    let mut yes = false;
    let mut idx = 0;

    while idx < args.len() {
        let arg = args[idx].as_str();
        if arg == "--cwd" {
            idx += 1;
            let val = args.get(idx).map(String::as_str).unwrap_or("");
            if val.trim().is_empty() || cwd.replace(PathBuf::from(val)).is_some() {
                return Err(invalid());
            }
        } else if let Some(val) = arg.strip_prefix("--cwd=") {
            if val.trim().is_empty() || cwd.replace(PathBuf::from(val)).is_some() {
                return Err(invalid());
            }
        } else if arg == "--plan-hash" {
            idx += 1;
            let val = args.get(idx).map(String::as_str).unwrap_or("");
            if val.trim().is_empty() || plan_hash.replace(val.to_owned()).is_some() {
                return Err(invalid());
            }
        } else if let Some(val) = arg.strip_prefix("--plan-hash=") {
            if val.trim().is_empty() || plan_hash.replace(val.to_owned()).is_some() {
                return Err(invalid());
            }
        } else {
            let duplicate = match arg {
                "--dry-run" => std::mem::replace(&mut dry_run, true),
                "--apply" => std::mem::replace(&mut apply, true),
                "--prune-stale" => std::mem::replace(&mut prune_stale, true),
                "--yes" => std::mem::replace(&mut yes, true),
                _ => return Err(invalid()),
            };
            if duplicate {
                return Err(invalid());
            }
        }
        idx += 1;
    }

    if (apply || yes) && dry_run {
        return Err(invalid());
    }
    if yes && !prune_stale && !apply {
        return Err(invalid());
    }
    let will_apply = apply || (prune_stale && yes);
    if plan_hash.is_some() && !will_apply {
        return Err(invalid());
    }

    if will_apply {
        return Ok(CliCommand::Doctor(DoctorCommand::PromptAudit {
            cwd,
            mode: PromptAuditMode::Apply { plan_hash },
        }));
    }
    if dry_run || prune_stale {
        return Ok(CliCommand::Doctor(DoctorCommand::PromptAudit {
            cwd,
            mode: PromptAuditMode::DryRun,
        }));
    }
    Ok(CliCommand::Doctor(DoctorCommand::Audit {
        audit: DoctorAudit::Prompt,
        cwd,
    }))
}

/// `goat2 doctor --storage [--dry-run] [--days <n>]`, flags in any order, each at most once.
fn parse_doctor_storage(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let invalid = |message: String| ParseError::new("invalid_arguments", message, json);
    let (mut storage, mut dry_run, mut days) = (false, false, None);
    let mut idx = 0;
    while idx < args.len() {
        let arg = args[idx].as_str();
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag == "--days" => (flag, Some(value)),
            _ => (arg, None),
        };
        let seen = match flag {
            "--storage" => std::mem::replace(&mut storage, true),
            "--dry-run" => std::mem::replace(&mut dry_run, true),
            "--days" => {
                let raw = match inline {
                    Some(value) => value,
                    None => {
                        idx += 1;
                        args.get(idx).map(String::as_str).unwrap_or("")
                    }
                };
                let parsed = raw
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n <= goat2_contracts::STORAGE_COMPACT_MAX_IDLE_DAYS)
                    .ok_or_else(|| {
                        invalid(format!(
                            "--days must be a whole number of days from 0 to {}",
                            goat2_contracts::STORAGE_COMPACT_MAX_IDLE_DAYS
                        ))
                    })?;
                days.replace(parsed).is_some()
            }
            other => {
                return Err(invalid(format!(
                    "unexpected argument: {}; {DOCTOR_USAGE}",
                    flag_name_only(other)
                )));
            }
        };
        if seen {
            return Err(invalid(format!("{flag} is given twice; {DOCTOR_USAGE}")));
        }
        idx += 1;
    }
    Ok(CliCommand::Doctor(DoctorCommand::Storage { dry_run, days }))
}

pub(super) fn parse_import(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((source, rest)) = args.split_first() else {
        return Err(ParseError::new("invalid_arguments", IMPORT_USAGE, json));
    };
    if source != "goat1" {
        return Err(ParseError::new("invalid_arguments", IMPORT_USAGE, json));
    }
    let mut from: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut idx = 0;
    while idx < rest.len() {
        let arg = rest[idx].as_str();
        if arg == "--dry-run" {
            dry_run = true;
            idx += 1;
        } else if arg == "--from" {
            idx += 1;
            from = Some(PathBuf::from(parse_non_empty_value(
                "--from",
                rest.get(idx),
                json,
            )?));
            idx += 1;
        } else if let Some(value) = arg.strip_prefix("--from=") {
            if value.trim().is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "--from cannot be empty",
                    json,
                ));
            }
            from = Some(PathBuf::from(value));
            idx += 1;
        } else {
            return Err(ParseError::new(
                "invalid_arguments",
                format!(
                    "unexpected argument: {}; {IMPORT_USAGE}",
                    flag_name_only(arg)
                ),
                json,
            ));
        }
    }
    Ok(CliCommand::Import(ImportCommand::Goat1 { from, dry_run }))
}
