//! Parsing `goat2 host` (#7237).

use super::*;

const HOST_USAGE: &str = "usage: goat2 host restart [--force]";

pub(super) fn parse_host(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["restart"] => Ok(CliCommand::HostRestart { force: false }),
        ["restart", "--force"] => Ok(CliCommand::HostRestart { force: true }),
        _ => Err(ParseError::new("invalid_arguments", HOST_USAGE, json)),
    }
}
