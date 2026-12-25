//! Argument parsing for `goat2 storage` hygiene commands (§2.8).

use std::path::PathBuf;

use goat2_host_diagnostics::storage_hygiene::DEFAULT_HYGIENE_AGE_DAYS;

use super::{CliCommand, ParseError, flag_name_only};

const STORAGE_USAGE: &str = "usage: goat2 storage <audit|breakdown|reclaim> [--days <n>] [--cache-dir <path>] [--dry-run | --yes] | goat2 storage reclaim --build-outputs [--dry-run | --yes]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageCommand {
    Audit {
        days: u32,
        cache_dir: Option<PathBuf>,
    },
    Breakdown {
        cache_dir: Option<PathBuf>,
    },
    Reclaim {
        days: u32,
        cache_dir: Option<PathBuf>,
        dry_run: bool,
        yes: bool,
    },
    /// Debug output of build tools in idle worktrees, through the running host.
    BuildOutputs {
        dry_run: bool,
        yes: bool,
    },
}

pub(super) fn parse_storage(rest: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, tail)) = rest.split_first() else {
        return Err(ParseError::new("invalid_arguments", STORAGE_USAGE, json));
    };
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Audit,
        Breakdown,
        Reclaim,
    }
    let mode = match sub.as_str() {
        "audit" | "status" => Mode::Audit,
        "breakdown" => Mode::Breakdown,
        "reclaim" | "clean" => Mode::Reclaim,
        _ => return Err(ParseError::new("invalid_arguments", STORAGE_USAGE, json)),
    };

    let mut days = DEFAULT_HYGIENE_AGE_DAYS;
    let mut build_outputs = false;
    let mut cache_dir: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut yes = false;

    let mut idx = 0usize;
    while idx < tail.len() {
        let arg = &tail[idx];
        match arg.as_str() {
            "--days" if mode != Mode::Breakdown => {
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
            "--dry-run" if mode == Mode::Reclaim => {
                dry_run = true;
            }
            "--yes" if mode == Mode::Reclaim => {
                yes = true;
            }
            "--build-outputs" if mode == Mode::Reclaim => {
                build_outputs = true;
            }
            other => {
                if mode != Mode::Breakdown
                    && let Some(raw) = other.strip_prefix("--days=")
                {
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

    if build_outputs {
        // The host's own setting says how long, and it looks in its own worktrees.
        if tail
            .iter()
            .any(|arg| arg.starts_with("--days") || arg.starts_with("--cache-dir"))
        {
            return Err(ParseError::new(
                "invalid_arguments",
                "--build-outputs takes neither --days nor --cache-dir",
                json,
            ));
        }
        return Ok(CliCommand::Storage(StorageCommand::BuildOutputs {
            dry_run,
            yes,
        }));
    }

    match mode {
        Mode::Audit => Ok(CliCommand::Storage(StorageCommand::Audit {
            days,
            cache_dir,
        })),
        Mode::Breakdown => Ok(CliCommand::Storage(StorageCommand::Breakdown { cache_dir })),
        Mode::Reclaim => Ok(CliCommand::Storage(StorageCommand::Reclaim {
            days,
            cache_dir,
            dry_run,
            yes,
        })),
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
