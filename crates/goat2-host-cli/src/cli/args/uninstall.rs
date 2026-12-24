//! Argument parsing for `goat2 uninstall`.

use super::{CliCommand, ParseError, flag_name_only};

const USAGE: &str = "usage: goat2 uninstall [--dry-run | --yes] [--purge-data]";

/// `goat2 uninstall`: takes this data folder's GOAT 2 server off the machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UninstallArgs {
    /// Only show what would go.
    pub dry_run: bool,
    /// Do it without asking.
    pub yes: bool,
    /// Delete the data folder (conversations, settings, sign-ins) as well.
    pub purge_data: bool,
}

pub(super) fn parse_uninstall(rest: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let refuse = |message: String| Err(ParseError::new("invalid_arguments", message, json));
    let mut args = UninstallArgs::default();
    for arg in rest {
        match arg.as_str() {
            "--dry-run" => args.dry_run = true,
            "--yes" => args.yes = true,
            "--purge-data" => args.purge_data = true,
            other => {
                return refuse(format!(
                    "unknown option '{}' ({USAGE})",
                    flag_name_only(other)
                ));
            }
        }
    }
    if args.dry_run && args.yes {
        return refuse("--dry-run and --yes cannot be combined".into());
    }
    Ok(CliCommand::Uninstall(args))
}
