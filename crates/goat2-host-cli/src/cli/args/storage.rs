//! Argument parsing for `goat2 storage` hygiene commands (§2.8).

use std::path::PathBuf;

use goat2_host_diagnostics::storage_hygiene::DEFAULT_HYGIENE_AGE_DAYS;

use super::{CliCommand, ParseError, flag_name_only};

const STORAGE_USAGE: &str =
    "usage: goat2 storage <audit|reclaim> [--days <n>] [--cache-dir <path>] [--dry-run | --yes]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageCommand {
    Audit {
        days: u32,
        cache_dir: Option<PathBuf>,
    },
    Reclaim {
        days: u32,
        cache_dir: Option<PathBuf>,
        dry_run: bool,
        yes: bool,
    },
}

pub(super) fn parse_storage(rest: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, tail)) = rest.split_first() else {
        return Err(ParseError::new("invalid_arguments", STORAGE_USAGE, json));
    };
    let is_reclaim = match sub.as_str() {
        "audit" | "status" => false,
        "reclaim" | "clean" => true,
        _ => return Err(ParseError::new("invalid_arguments", STORAGE_USAGE, json)),
    };

    let mut days = DEFAULT_HYGIENE_AGE_DAYS;
    let mut cache_dir: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut yes = false;

    let mut idx = 0usize;
    while idx < tail.len() {
        let arg = &tail[idx];
        match arg.as_str() {
            "--days" => {
                idx += 1;
                let Some(raw) = tail.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--days requires a positive integer",
                        json,
                    ));
                };
                days = parse_days(raw, json)?;
            }
            "--cache-dir" => {
                idx += 1;
                let Some(raw) = tail.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--cache-dir requires a path",
                        json,
                    ));
                };
                if raw.trim().is_empty() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--cache-dir cannot be empty",
                        json,
                    ));
                }
                cache_dir = Some(PathBuf::from(raw));
            }
            "--dry-run" if is_reclaim => {
                dry_run = true;
            }
            "--yes" if is_reclaim => {
                yes = true;
            }
            other => {
                if let Some(raw) = other.strip_prefix("--days=") {
                    days = parse_days(raw, json)?;
                } else if let Some(raw) = other.strip_prefix("--cache-dir=") {
                    if raw.trim().is_empty() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--cache-dir cannot be empty",
                            json,
                        ));
                    }
                    cache_dir = Some(PathBuf::from(raw));
                } else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!(
                            "unknown option '{}' ({STORAGE_USAGE})",
                            flag_name_only(other)
                        ),
                        json,
                    ));
                }
            }
        }
        idx += 1;
    }

    if dry_run && yes {
        return Err(ParseError::new(
            "invalid_arguments",
            "--dry-run and --yes cannot be combined",
            json,
        ));
    }

    if is_reclaim {
        Ok(CliCommand::Storage(StorageCommand::Reclaim {
            days,
            cache_dir,
            dry_run,
            yes,
        }))
    } else {
        Ok(CliCommand::Storage(StorageCommand::Audit {
            days,
            cache_dir,
        }))
    }
}

fn parse_days(raw: &str, json: bool) -> Result<u32, ParseError> {
    match raw.parse::<u32>() {
        Ok(n) if n >= 1 => Ok(n),
        _ => Err(ParseError::new(
            "invalid_arguments",
            "--days must be an integer >= 1",
            json,
        )),
    }
}
