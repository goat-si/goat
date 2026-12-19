//! `goat2 settings`, `provider`, `machines`, `computer-use` and `usage` argument parsing.

use super::*;

pub(super) fn parse_settings(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

pub(super) fn parse_provider(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

pub(super) fn parse_provider_update(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

pub(super) fn parse_code_mode_arg(raw: &str, json: bool) -> Result<ProviderCodeMode, ParseError> {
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

pub(super) fn parse_bool_arg(flag: &str, raw: &str, json: bool) -> Result<bool, ParseError> {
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

pub(super) fn parse_machines(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "machines requires a subcommand: status | connect | trust | forget | decommission | decommissions | voters",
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
        "decommission" => Ok(CliCommand::MachinesDecommission(
            crate::cli::domains::decommission_cmd::parse(rest, json)?,
        )),
        "decommissions" => match rest {
            [] => Ok(CliCommand::MachinesDecommissions { node_id: None }),
            [node_id] => {
                validate_device_id(node_id, json)?;
                Ok(CliCommand::MachinesDecommissions {
                    node_id: Some(node_id.clone()),
                })
            }
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 machines decommissions [node_id]",
                json,
            )),
        },
        "voters" => Ok(CliCommand::MachinesVoters(
            crate::cli::domains::voters_cmd::parse(rest, json)?,
        )),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!(
                "unknown machines subcommand '{other}'; expected status, connect, trust, forget, decommission, decommissions, or voters"
            ),
            json,
        )),
    }
}

pub(super) fn parse_computer_use(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let usage = "usage: goat2 computer-use on|off|install-driver|snapshot --pid <pid> --window-id <id> [--app <bundle_id_or_path>] [--since <snapshot_id>] [--compact] [--read-only]";
    match args {
        [mode] => match mode.as_str() {
            "on" => Ok(CliCommand::ComputerUse { enabled: true }),
            "off" => Ok(CliCommand::ComputerUse { enabled: false }),
            "install-driver" => Ok(CliCommand::ComputerUseInstallDriver),
            _ => Err(ParseError::new("invalid_arguments", usage, json)),
        },
        [mode, rest @ ..] if mode == "snapshot" => parse_computer_use_snapshot(rest, json),
        _ => Err(ParseError::new("invalid_arguments", usage, json)),
    }
}

fn parse_computer_use_snapshot(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let usage = "usage: goat2 computer-use snapshot --pid <pid> --window-id <id> [--app <bundle_id_or_path>] [--since <snapshot_id>] [--compact] [--read-only]";
    let mut pid: Option<u64> = None;
    let mut window_id: Option<u64> = None;
    let mut app: Option<String> = None;
    let mut since: Option<String> = None;
    let mut compact = false;
    let mut read_only = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--pid" => {
                i += 1;
                let Some(raw) = args.get(i) else {
                    return Err(ParseError::new("invalid_arguments", usage, json));
                };
                let parsed = raw.parse::<u64>().ok().filter(|&v| v > 1).ok_or_else(|| {
                    ParseError::new(
                        "invalid_arguments",
                        "--pid must be a positive process id (> 1)",
                        json,
                    )
                })?;
                pid = Some(parsed);
            }
            "--window-id" => {
                i += 1;
                let Some(raw) = args.get(i) else {
                    return Err(ParseError::new("invalid_arguments", usage, json));
                };
                let parsed = raw.parse::<u64>().ok().filter(|&v| v > 0).ok_or_else(|| {
                    ParseError::new(
                        "invalid_arguments",
                        "--window-id must be a positive window id",
                        json,
                    )
                })?;
                window_id = Some(parsed);
            }
            "--app" => {
                i += 1;
                let Some(raw) = args.get(i).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--app requires a non-empty bundle id or executable path",
                        json,
                    ));
                };
                app = Some(raw.to_owned());
            }
            "--since" => {
                i += 1;
                let Some(raw) = args.get(i).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--since requires a non-empty snapshot id",
                        json,
                    ));
                };
                since = Some(raw.to_owned());
            }
            "--compact" => compact = true,
            "--read-only" => read_only = true,
            _ => return Err(ParseError::new("invalid_arguments", usage, json)),
        }
        i += 1;
    }
    let (Some(pid), Some(window_id)) = (pid, window_id) else {
        return Err(ParseError::new("invalid_arguments", usage, json));
    };
    Ok(CliCommand::ComputerUseSnapshot {
        pid,
        window_id,
        app,
        since,
        compact,
        read_only,
    })
}

pub(super) fn parse_usage_window(raw: &str, json: bool) -> Result<UsageLedgerWindow, ParseError> {
    match raw {
        "today" => Ok(UsageLedgerWindow::Today),
        "7d" | "week7d" => Ok(UsageLedgerWindow::Week7d),
        "30d" | "month30d" => Ok(UsageLedgerWindow::Month30d),
        "90d" | "quarter90d" => Ok(UsageLedgerWindow::Quarter90d),
        "all" => Ok(UsageLedgerWindow::All),
        _ => Err(ParseError::new(
            "invalid_arguments",
            format!("invalid --window value '{raw}'; expected today, 7d, 30d, 90d, or all"),
            json,
        )),
    }
}

pub(super) fn parse_usage(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut window = UsageLedgerWindow::Today;
    let mut refresh = false;
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--refresh" => {
                refresh = true;
                idx += 1;
            }
            "--window" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--window requires one of: today, 7d, 30d, all",
                        json,
                    ));
                };
                window = parse_usage_window(val, json)?;
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--window=") {
                    window = parse_usage_window(val, json)?;
                    idx += 1;
                } else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!(
                            "unexpected argument '{other}'; usage: goat2 usage [--window today|7d|30d|all] [--refresh]"
                        ),
                        json,
                    ));
                }
            }
        }
    }
    Ok(CliCommand::Usage { window, refresh })
}
