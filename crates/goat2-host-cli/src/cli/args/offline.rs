//! Arguments of the commands that need no host: goat2 usage receipt and goat2 schema.

use std::path::PathBuf;

use goat2_contracts::UsageLedgerWindow;

use super::provider::parse_usage_window;
use super::{CliCommand, ParseError, flag_name_only};

const RECEIPT_USAGE: &str = "usage: goat2 usage receipt [--window today|7d|30d|90d|all] | goat2 usage receipt --verify <file>";
const SCHEMA_USAGE: &str = "usage: goat2 schema [--list] [<name>...] [--format json|typescript]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiptCommand {
    Create { window: UsageLedgerWindow },
    Verify { file: PathBuf },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaFormat {
    Json,
    TypeScript,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaArgs {
    /// Names only.
    pub list: bool,
    /// All types when empty.
    pub names: Vec<String>,
    pub format: SchemaFormat,
}

/// The value of --flag value or --flag=value at args[*at], moving at past it.
pub(super) fn flag_value<'a>(args: &'a [String], at: &mut usize, flag: &str) -> Option<&'a str> {
    let arg = args[*at].as_str();
    if let Some(value) = arg
        .strip_prefix(flag)
        .and_then(|rest| rest.strip_prefix('='))
    {
        return Some(value);
    }
    *at += 1;
    args.get(*at).map(String::as_str)
}

pub(super) fn is_flag(arg: &str, flag: &str) -> bool {
    arg.strip_prefix(flag)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
}

pub(super) fn parse_receipt(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let invalid = || ParseError::new("invalid_arguments", RECEIPT_USAGE, json);
    let mut window = None;
    let mut verify = None;
    let mut at = 0;
    while at < args.len() {
        let arg = args[at].as_str();
        if is_flag(arg, "--window") && window.is_none() {
            let value = flag_value(args, &mut at, "--window").ok_or_else(invalid)?;
            window = Some(parse_usage_window(value, json)?);
        } else if is_flag(arg, "--verify") && verify.is_none() {
            let value = flag_value(args, &mut at, "--verify").ok_or_else(invalid)?;
            verify = Some(value).filter(|value| !value.is_empty());
            verify.ok_or_else(invalid)?;
        } else {
            return Err(invalid());
        }
        at += 1;
    }
    Ok(CliCommand::UsageReceipt(match (verify, window) {
        (Some(file), None) => ReceiptCommand::Verify { file: file.into() },
        (None, window) => ReceiptCommand::Create {
            window: window.unwrap_or(UsageLedgerWindow::Today),
        },
        (Some(_), Some(_)) => return Err(invalid()),
    }))
}

pub(super) fn parse_schema(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let invalid = |detail: String| {
        ParseError::new("invalid_arguments", format!("{detail}{SCHEMA_USAGE}"), json)
    };
    let mut parsed = SchemaArgs {
        list: false,
        names: Vec::new(),
        format: SchemaFormat::Json,
    };
    let mut at = 0;
    while at < args.len() {
        let arg = args[at].as_str();
        if arg == "--list" {
            parsed.list = true;
        } else if is_flag(arg, "--format") {
            parsed.format = match flag_value(args, &mut at, "--format") {
                Some("json") => SchemaFormat::Json,
                Some("typescript" | "ts") => SchemaFormat::TypeScript,
                _ => return Err(invalid(String::new())),
            };
        } else if arg.starts_with('-') {
            return Err(invalid(format!("unknown option {}; ", flag_name_only(arg))));
        } else if arg.is_empty() || !arg.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(invalid(
                "a type name has letters and digits only; ".to_owned(),
            ));
        } else {
            parsed.names.push(arg.to_owned());
        }
        at += 1;
    }
    if parsed.list && !parsed.names.is_empty() {
        return Err(invalid(String::new()));
    }
    Ok(CliCommand::Schema(parsed))
}
