//! Parsing `goat2 doctor` and `goat2 import` (#5518).

use std::path::PathBuf;

use super::*;

const DOCTOR_USAGE: &str = "usage: goat2 doctor --reindex-threads";
const IMPORT_USAGE: &str = "usage: goat2 import goat1 [--from <dir>] [--dry-run]";

pub(super) fn parse_doctor(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    match args {
        [flag] if flag == "--reindex-threads" => {
            Ok(CliCommand::Doctor(DoctorCommand::ReindexThreads))
        }
        _ => Err(ParseError::new("invalid_arguments", DOCTOR_USAGE, json)),
    }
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
