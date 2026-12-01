//! Manual argument parser for the `goat2` CLI (matching `config.rs` style).

use std::path::PathBuf;

use goat2_contracts::{MachineInterest, ProviderCodeMode};

/// Top-level usage text printed for `-h` / `--help`.
pub const HELP_TEXT: &str = "\
Usage: goat2 [GLOBAL OPTIONS] <COMMAND>

Global options (may appear anywhere):
  --json                 Emit compact JSON output
  --data-dir <path>      Override the GOAT 2 data directory (default: GOAT2_DATA_DIR or ~/.goat2)
  -h, --help             Show this help message

Commands:
  settings get [key]
  settings set <key> <value>
  provider list
  provider enable <instance_id>
  provider disable <instance_id>
  provider update <instance_id> [--code-mode auto|off] [--enabled true|false]
  provider default <instance_id> [model]
  provider check [instance_id] [--refresh-models]
  machines status [node_id]
  machines connect <node_id> [--name <name>] [--interest focus|visible|summary]
  machines trust <pen_node_id> <device_id>
  machines forget <node_id>
  computer-use on|off";

/// Parsed CLI invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCli {
    pub json: bool,
    pub data_dir: Option<PathBuf>,
    pub command: CliCommand,
}

/// Supported CLI subcommands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    Help,
    SettingsGet {
        key: Option<String>,
    },
    SettingsSet {
        key: String,
        value: String,
    },
    ProviderList,
    ProviderEnable {
        instance_id: String,
    },
    ProviderDisable {
        instance_id: String,
    },
    ProviderUpdate {
        instance_id: String,
        enabled: Option<bool>,
        code_mode: Option<ProviderCodeMode>,
    },
    ProviderDefault {
        instance_id: String,
        model: Option<String>,
    },
    ProviderCheck {
        instance_id: Option<String>,
        refresh_models: bool,
    },
    MachinesStatus {
        node_id: Option<String>,
    },
    MachinesConnect {
        node_id: String,
        name: Option<String>,
        interest: Option<MachineInterest>,
    },
    MachinesTrust {
        pen_node_id: String,
        device_id: String,
    },
    MachinesForget {
        node_id: String,
    },
    ComputerUse {
        enabled: bool,
    },
}

/// Structured parse failure (never echoes secret-bearing values).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub code: String,
    pub message: String,
    pub json: bool,
}

impl ParseError {
    fn new(code: impl Into<String>, message: impl Into<String>, json: bool) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            json,
        }
    }
}

/// Parse CLI arguments (excluding argv[0]).
pub fn parse<I, S>(argv: I) -> Result<ParsedCli, ParseError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let raw: Vec<String> = argv.into_iter().map(Into::into).collect();
    // Detect --json up front so even flag errors serialize cleanly when --json was requested.
    let mut json = false;
    for arg in &raw {
        if arg == "--" {
            break;
        }
        if arg == "--json" {
            json = true;
        }
    }

    let mut data_dir: Option<PathBuf> = None;
    let mut help = false;
    let mut rest: Vec<String> = Vec::with_capacity(raw.len());
    let mut idx = 0;
    let mut after_double_dash = false;

    while idx < raw.len() {
        let arg = &raw[idx];
        if after_double_dash {
            rest.push(arg.clone());
            idx += 1;
            continue;
        }
        match arg.as_str() {
            "--" => {
                after_double_dash = true;
                idx += 1;
            }
            "--json" => {
                json = true;
                idx += 1;
            }
            "-h" | "--help" => {
                help = true;
                idx += 1;
            }
            "--data-dir" => {
                idx += 1;
                let Some(val) = raw.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--data-dir requires a path",
                        json,
                    ));
                };
                if val.is_empty() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--data-dir cannot be empty",
                        json,
                    ));
                }
                data_dir = Some(PathBuf::from(val));
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--data-dir=") {
                    if val.is_empty() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--data-dir cannot be empty",
                            json,
                        ));
                    }
                    data_dir = Some(PathBuf::from(val));
                } else {
                    rest.push(arg.clone());
                }
                idx += 1;
            }
        }
    }

    if help {
        return Ok(ParsedCli {
            json,
            data_dir,
            command: CliCommand::Help,
        });
    }

    let command = parse_command(&rest, json)?;
    Ok(ParsedCli {
        json,
        data_dir,
        command,
    })
}

fn parse_command(rest: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((head, tail)) = rest.split_first() else {
        return Err(ParseError::new(
            "missing_command",
            "missing subcommand; run `goat2 --help` for usage",
            json,
        ));
    };

    match head.as_str() {
        "settings" => parse_settings(tail, json),
        "provider" | "providers" => parse_provider(tail, json),
        "machines" | "machine" => parse_machines(tail, json),
        "computer-use" => parse_computer_use(tail, json),
        other if other.starts_with('-') => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown option: {other}"),
            json,
        )),
        other => Err(ParseError::new(
            "unknown_command",
            format!("unknown command '{other}'; run `goat2 --help` for usage"),
            json,
        )),
    }
}

fn parse_settings(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "settings requires a subcommand: get | set",
            json,
        ));
    };
    match sub.as_str() {
        "get" => match rest {
            [] => Ok(CliCommand::SettingsGet { key: None }),
            [key] => {
                reject_flag(key, json)?;
                if key.trim().is_empty() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "setting key cannot be empty",
                        json,
                    ));
                }
                Ok(CliCommand::SettingsGet {
                    key: Some(key.clone()),
                })
            }
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 settings get [key]",
                json,
            )),
        },
        "set" => match rest {
            [key, value] => {
                reject_flag(key, json)?;
                if key.trim().is_empty() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "setting key cannot be empty",
                        json,
                    ));
                }
                Ok(CliCommand::SettingsSet {
                    key: key.clone(),
                    value: value.clone(),
                })
            }
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 settings set <key> <value>",
                json,
            )),
        },
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown settings subcommand '{other}'; expected get or set"),
            json,
        )),
    }
}

fn parse_provider(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "provider requires a subcommand: list | enable | disable | default | check",
            json,
        ));
    };
    match sub.as_str() {
        "list" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 provider list",
                    json,
                ));
            }
            Ok(CliCommand::ProviderList)
        }
        "enable" => match rest {
            [id] => {
                validate_provider_id(id, json)?;
                Ok(CliCommand::ProviderEnable {
                    instance_id: id.clone(),
                })
            }
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 provider enable <instance_id>",
                json,
            )),
        },
        "disable" => match rest {
            [id] => {
                validate_provider_id(id, json)?;
                Ok(CliCommand::ProviderDisable {
                    instance_id: id.clone(),
                })
            }
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 provider disable <instance_id>",
                json,
            )),
        },
        "update" => parse_provider_update(rest, json),
        "default" => match rest {
            [id] => {
                validate_provider_id(id, json)?;
                Ok(CliCommand::ProviderDefault {
                    instance_id: id.clone(),
                    model: None,
                })
            }
            [id, model] => {
                validate_provider_id(id, json)?;
                reject_flag(model, json)?;
                if model.trim().is_empty() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "model cannot be empty",
                        json,
                    ));
                }
                Ok(CliCommand::ProviderDefault {
                    instance_id: id.clone(),
                    model: Some(model.clone()),
                })
            }
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 provider default <instance_id> [model]",
                json,
            )),
        },
        "check" => {
            let mut instance_id: Option<String> = None;
            let mut refresh_models = false;
            for arg in rest {
                if arg == "--refresh-models" {
                    refresh_models = true;
                } else if arg.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for provider check: {arg}"),
                        json,
                    ));
                } else if instance_id.is_none() {
                    validate_provider_id(arg, json)?;
                    instance_id = Some(arg.clone());
                } else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "usage: goat2 provider check [instance_id] [--refresh-models]",
                        json,
                    ));
                }
            }
            Ok(CliCommand::ProviderCheck {
                instance_id,
                refresh_models,
            })
        }
        other => Err(ParseError::new(
            "invalid_arguments",
            format!(
                "unknown provider subcommand '{other}'; expected list, enable, disable, update, default, or check"
            ),
            json,
        )),
    }
}

fn parse_provider_update(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut instance_id: Option<String> = None;
    let mut enabled: Option<bool> = None;
    let mut code_mode: Option<ProviderCodeMode> = None;
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--code-mode" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--code-mode requires a value (auto | off)",
                        json,
                    ));
                };
                code_mode = Some(parse_code_mode_arg(val, json)?);
                idx += 1;
            }
            "--enabled" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--enabled requires a value (true | false)",
                        json,
                    ));
                };
                enabled = Some(parse_bool_arg("--enabled", val, json)?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--code-mode=") {
                    code_mode = Some(parse_code_mode_arg(val, json)?);
                } else if let Some(val) = other.strip_prefix("--enabled=") {
                    enabled = Some(parse_bool_arg("--enabled", val, json)?);
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for provider update: {other}"),
                        json,
                    ));
                } else {
                    if instance_id.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "usage: goat2 provider update <instance_id> [--code-mode auto|off] [--enabled true|false]",
                            json,
                        ));
                    }
                    validate_provider_id(other, json)?;
                    instance_id = Some(other.to_owned());
                }
                idx += 1;
            }
        }
    }
    let Some(instance_id) = instance_id else {
        return Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 provider update <instance_id> [--code-mode auto|off] [--enabled true|false]",
            json,
        ));
    };
    if enabled.is_none() && code_mode.is_none() {
        return Err(ParseError::new(
            "invalid_arguments",
            "provider update requires at least one of --code-mode or --enabled",
            json,
        ));
    }
    Ok(CliCommand::ProviderUpdate {
        instance_id,
        enabled,
        code_mode,
    })
}

fn parse_code_mode_arg(raw: &str, json: bool) -> Result<ProviderCodeMode, ParseError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(ProviderCodeMode::Auto),
        "off" => Ok(ProviderCodeMode::Off),
        _ => Err(ParseError::new(
            "invalid_code_mode",
            "invalid --code-mode value; expected auto or off",
            json,
        )),
    }
}

fn parse_bool_arg(flag: &str, raw: &str, json: bool) -> Result<bool, ParseError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(ParseError::new(
            "invalid_arguments",
            format!("invalid {flag} value; expected true or false"),
            json,
        )),
    }
}

fn parse_machines(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "machines requires a subcommand: status | connect | trust | forget",
            json,
        ));
    };
    match sub.as_str() {
        "status" => match rest {
            [] => Ok(CliCommand::MachinesStatus { node_id: None }),
            [node_id] => {
                validate_device_id(node_id, json)?;
                Ok(CliCommand::MachinesStatus {
                    node_id: Some(node_id.clone()),
                })
            }
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 machines status [node_id]",
                json,
            )),
        },
        "connect" => {
            let mut node_id: Option<String> = None;
            let mut name: Option<String> = None;
            let mut interest: Option<MachineInterest> = None;
            let mut idx = 0;
            while idx < rest.len() {
                let arg = &rest[idx];
                match arg.as_str() {
                    "--name" => {
                        idx += 1;
                        let Some(val) = rest.get(idx) else {
                            return Err(ParseError::new(
                                "invalid_arguments",
                                "--name requires a value",
                                json,
                            ));
                        };
                        name = Some(validate_machine_name(val, json)?);
                        idx += 1;
                    }
                    "--interest" => {
                        idx += 1;
                        let Some(val) = rest.get(idx) else {
                            return Err(ParseError::new(
                                "invalid_arguments",
                                "--interest requires a value (focus | visible | summary)",
                                json,
                            ));
                        };
                        interest = Some(parse_interest_arg(val, json)?);
                        idx += 1;
                    }
                    other => {
                        if let Some(val) = other.strip_prefix("--name=") {
                            name = Some(validate_machine_name(val, json)?);
                        } else if let Some(val) = other.strip_prefix("--interest=") {
                            interest = Some(parse_interest_arg(val, json)?);
                        } else if other.starts_with('-') {
                            return Err(ParseError::new(
                                "invalid_arguments",
                                format!("unknown option for machines connect: {other}"),
                                json,
                            ));
                        } else {
                            if node_id.is_some() {
                                return Err(ParseError::new(
                                    "invalid_arguments",
                                    "usage: goat2 machines connect <node_id> [--name <name>] [--interest focus|visible|summary]",
                                    json,
                                ));
                            }
                            validate_device_id(other, json)?;
                            node_id = Some(other.to_owned());
                        }
                        idx += 1;
                    }
                }
            }
            let Some(node_id) = node_id else {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 machines connect <node_id> [--name <name>] [--interest focus|visible|summary]",
                    json,
                ));
            };
            Ok(CliCommand::MachinesConnect {
                node_id,
                name,
                interest,
            })
        }
        "trust" => match rest {
            [pen_node_id, device_id] => {
                reject_flag(pen_node_id, json)?;
                reject_flag(device_id, json)?;
                if !crate::control::machine::validate_pen_node_id(pen_node_id) {
                    return Err(ParseError::new(
                        "invalid_pen_node_id",
                        "pen_node_id must be 26 lowercase base32 characters (a-z, 2-7)",
                        json,
                    ));
                }
                validate_device_id(device_id, json)?;
                Ok(CliCommand::MachinesTrust {
                    pen_node_id: pen_node_id.clone(),
                    device_id: device_id.clone(),
                })
            }
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 machines trust <pen_node_id> <device_id>",
                json,
            )),
        },
        "forget" => match rest {
            [node_id] => {
                validate_device_id(node_id, json)?;
                Ok(CliCommand::MachinesForget {
                    node_id: node_id.clone(),
                })
            }
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 machines forget <node_id>",
                json,
            )),
        },
        other => Err(ParseError::new(
            "invalid_arguments",
            format!(
                "unknown machines subcommand '{other}'; expected status, connect, trust, or forget"
            ),
            json,
        )),
    }
}

fn parse_computer_use(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    match args {
        [mode] => match mode.as_str() {
            "on" => Ok(CliCommand::ComputerUse { enabled: true }),
            "off" => Ok(CliCommand::ComputerUse { enabled: false }),
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 computer-use on|off",
                json,
            )),
        },
        _ => Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 computer-use on|off",
            json,
        )),
    }
}

fn reject_flag(arg: &str, json: bool) -> Result<(), ParseError> {
    if arg.starts_with('-') {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("unexpected option: {arg}"),
            json,
        ));
    }
    Ok(())
}

fn validate_provider_id(id: &str, json: bool) -> Result<(), ParseError> {
    reject_flag(id, json)?;
    if !crate::control::provider::validate_instance_id(id) {
        return Err(ParseError::new(
            "invalid_instance_id",
            "invalid provider instance id",
            json,
        ));
    }
    Ok(())
}

fn validate_device_id(id: &str, json: bool) -> Result<(), ParseError> {
    reject_flag(id, json)?;
    if !crate::control::machine::validate_device_id(id) {
        return Err(ParseError::new(
            "invalid_node_id",
            "invalid machine node id",
            json,
        ));
    }
    Ok(())
}

fn validate_machine_name(raw: &str, json: bool) -> Result<String, ParseError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > 256
        || trimmed.chars().any(char::is_control)
        || trimmed.contains(['\u{2028}', '\u{2029}'])
    {
        return Err(ParseError::new(
            "invalid_arguments",
            "machine name must be non-empty printable text (at most 256 UTF-16 units)",
            json,
        ));
    }
    Ok(trimmed.to_owned())
}

fn parse_interest_arg(raw: &str, json: bool) -> Result<MachineInterest, ParseError> {
    crate::control::machine::parse_interest(raw).ok_or_else(|| {
        ParseError::new(
            "invalid_interest",
            "invalid interest level; expected focus, visible, or summary",
            json,
        )
    })
}
