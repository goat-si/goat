//! \`goat2 service\` and \`goat2 update\` argument parsing.

use super::*;

pub(super) fn parse_platform_arg(raw: &str, json: bool) -> Result<ServicePlatform, ParseError> {
    ServicePlatform::parse(raw).ok_or_else(|| {
        ParseError::new(
            "invalid_arguments",
            format!("invalid --platform value '{raw}'; expected launchd or systemd"),
            json,
        )
    })
}

pub(super) fn parse_service_label(raw: &str, json: bool) -> Result<String, ParseError> {
    validate_label(raw).map_err(|msg| ParseError::new("invalid_arguments", msg, json))
}

pub(super) fn parse_non_empty_value<'a>(
    flag: &str,
    val: Option<&'a String>,
    json: bool,
) -> Result<&'a str, ParseError> {
    let Some(v) = val else {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("{flag} requires a value"),
            json,
        ));
    };
    if v.trim().is_empty() {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("{flag} cannot be empty"),
            json,
        ));
    }
    Ok(v.as_str())
}

pub(super) fn parse_service(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "service requires a subcommand: install | uninstall | status",
            json,
        ));
    };
    match sub.as_str() {
        "install" => {
            let mut dry_run = false;
            let mut platform: Option<ServicePlatform> = None;
            let mut host_bin: Option<PathBuf> = None;
            let mut label: Option<String> = None;
            let mut idx = 0;
            while idx < rest.len() {
                let arg = &rest[idx];
                match arg.as_str() {
                    "--dry-run" => {
                        dry_run = true;
                        idx += 1;
                    }
                    "--platform" => {
                        idx += 1;
                        let val = parse_non_empty_value("--platform", rest.get(idx), json)?;
                        platform = Some(parse_platform_arg(val, json)?);
                        idx += 1;
                    }
                    "--host-bin" => {
                        idx += 1;
                        let val = parse_non_empty_value("--host-bin", rest.get(idx), json)?;
                        host_bin = Some(PathBuf::from(val));
                        idx += 1;
                    }
                    "--label" => {
                        idx += 1;
                        let val = parse_non_empty_value("--label", rest.get(idx), json)?;
                        label = Some(parse_service_label(val, json)?);
                        idx += 1;
                    }
                    other => {
                        if let Some(val) = other.strip_prefix("--platform=") {
                            platform = Some(parse_platform_arg(val, json)?);
                        } else if let Some(val) = other.strip_prefix("--host-bin=") {
                            if val.trim().is_empty() {
                                return Err(ParseError::new(
                                    "invalid_arguments",
                                    "--host-bin cannot be empty",
                                    json,
                                ));
                            }
                            host_bin = Some(PathBuf::from(val));
                        } else if let Some(val) = other.strip_prefix("--label=") {
                            label = Some(parse_service_label(val, json)?);
                        } else {
                            return Err(ParseError::new(
                                "invalid_arguments",
                                format!(
                                    "unexpected argument '{other}'; usage: goat2 service install [--dry-run] [--platform launchd|systemd] [--host-bin <path>] [--label <label>]"
                                ),
                                json,
                            ));
                        }
                        idx += 1;
                    }
                }
            }
            Ok(CliCommand::ServiceInstall {
                dry_run,
                platform,
                host_bin,
                label,
            })
        }
        "uninstall" => {
            let mut dry_run = false;
            let mut platform: Option<ServicePlatform> = None;
            let mut label: Option<String> = None;
            let mut idx = 0;
            while idx < rest.len() {
                let arg = &rest[idx];
                match arg.as_str() {
                    "--dry-run" => {
                        dry_run = true;
                        idx += 1;
                    }
                    "--platform" => {
                        idx += 1;
                        let val = parse_non_empty_value("--platform", rest.get(idx), json)?;
                        platform = Some(parse_platform_arg(val, json)?);
                        idx += 1;
                    }
                    "--label" => {
                        idx += 1;
                        let val = parse_non_empty_value("--label", rest.get(idx), json)?;
                        label = Some(parse_service_label(val, json)?);
                        idx += 1;
                    }
                    other => {
                        if let Some(val) = other.strip_prefix("--platform=") {
                            platform = Some(parse_platform_arg(val, json)?);
                        } else if let Some(val) = other.strip_prefix("--label=") {
                            label = Some(parse_service_label(val, json)?);
                        } else {
                            return Err(ParseError::new(
                                "invalid_arguments",
                                format!(
                                    "unexpected argument '{other}'; usage: goat2 service uninstall [--dry-run] [--platform launchd|systemd] [--label <label>]"
                                ),
                                json,
                            ));
                        }
                        idx += 1;
                    }
                }
            }
            Ok(CliCommand::ServiceUninstall {
                dry_run,
                platform,
                label,
            })
        }
        "status" => {
            let mut platform: Option<ServicePlatform> = None;
            let mut label: Option<String> = None;
            let mut idx = 0;
            while idx < rest.len() {
                let arg = &rest[idx];
                match arg.as_str() {
                    "--platform" => {
                        idx += 1;
                        let val = parse_non_empty_value("--platform", rest.get(idx), json)?;
                        platform = Some(parse_platform_arg(val, json)?);
                        idx += 1;
                    }
                    "--label" => {
                        idx += 1;
                        let val = parse_non_empty_value("--label", rest.get(idx), json)?;
                        label = Some(parse_service_label(val, json)?);
                        idx += 1;
                    }
                    other => {
                        if let Some(val) = other.strip_prefix("--platform=") {
                            platform = Some(parse_platform_arg(val, json)?);
                        } else if let Some(val) = other.strip_prefix("--label=") {
                            label = Some(parse_service_label(val, json)?);
                        } else {
                            return Err(ParseError::new(
                                "invalid_arguments",
                                format!(
                                    "unexpected argument '{other}'; usage: goat2 service status [--platform launchd|systemd] [--label <label>]"
                                ),
                                json,
                            ));
                        }
                        idx += 1;
                    }
                }
            }
            Ok(CliCommand::ServiceStatus { platform, label })
        }
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown service subcommand '{other}'; expected install, uninstall, or status"),
            json,
        )),
    }
}

pub(super) fn parse_update(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let (sub, rest) = match args.split_first() {
        None => ("check", &[][..]),
        Some((first, _)) if first.starts_with('-') => ("check", args),
        Some((first, tail)) => (first.as_str(), tail),
    };

    match sub {
        "check" => {
            let mut version: Option<String> = None;
            let mut base_url: Option<String> = None;
            let mut prefix: Option<PathBuf> = None;
            let mut idx = 0;
            while idx < rest.len() {
                let arg = &rest[idx];
                match arg.as_str() {
                    "--version" => {
                        idx += 1;
                        version = Some(
                            parse_non_empty_value("--version", rest.get(idx), json)?.to_owned(),
                        );
                        idx += 1;
                    }
                    "--base-url" => {
                        idx += 1;
                        base_url = Some(
                            parse_non_empty_value("--base-url", rest.get(idx), json)?.to_owned(),
                        );
                        idx += 1;
                    }
                    "--prefix" => {
                        idx += 1;
                        prefix = Some(PathBuf::from(parse_non_empty_value(
                            "--prefix",
                            rest.get(idx),
                            json,
                        )?));
                        idx += 1;
                    }
                    other => {
                        if let Some(val) = other.strip_prefix("--version=") {
                            if val.trim().is_empty() {
                                return Err(ParseError::new(
                                    "invalid_arguments",
                                    "--version cannot be empty",
                                    json,
                                ));
                            }
                            version = Some(val.to_owned());
                        } else if let Some(val) = other.strip_prefix("--base-url=") {
                            if val.trim().is_empty() {
                                return Err(ParseError::new(
                                    "invalid_arguments",
                                    "--base-url cannot be empty",
                                    json,
                                ));
                            }
                            base_url = Some(val.to_owned());
                        } else if let Some(val) = other.strip_prefix("--prefix=") {
                            if val.trim().is_empty() {
                                return Err(ParseError::new(
                                    "invalid_arguments",
                                    "--prefix cannot be empty",
                                    json,
                                ));
                            }
                            prefix = Some(PathBuf::from(val));
                        } else {
                            return Err(ParseError::new(
                                "invalid_arguments",
                                format!(
                                    "unexpected argument '{other}'; usage: goat2 update check [--version <ver>] [--base-url <url>] [--prefix <path>]"
                                ),
                                json,
                            ));
                        }
                        idx += 1;
                    }
                }
            }
            Ok(CliCommand::UpdateCheck {
                version,
                base_url,
                prefix,
            })
        }
        "apply" => {
            let mut archive: Option<PathBuf> = None;
            let mut sha256: Option<String> = None;
            let mut base_url: Option<String> = None;
            let mut version: Option<String> = None;
            let mut prefix: Option<PathBuf> = None;
            let mut stage_only = false;
            let mut yes = false;
            let mut idx = 0;
            while idx < rest.len() {
                let arg = &rest[idx];
                match arg.as_str() {
                    "--stage-only" => {
                        stage_only = true;
                        idx += 1;
                    }
                    "--yes" => {
                        yes = true;
                        idx += 1;
                    }
                    "--archive" => {
                        idx += 1;
                        archive = Some(PathBuf::from(parse_non_empty_value(
                            "--archive",
                            rest.get(idx),
                            json,
                        )?));
                        idx += 1;
                    }
                    "--sha256" => {
                        idx += 1;
                        sha256 = Some(
                            parse_non_empty_value("--sha256", rest.get(idx), json)?.to_owned(),
                        );
                        idx += 1;
                    }
                    "--base-url" => {
                        idx += 1;
                        base_url = Some(
                            parse_non_empty_value("--base-url", rest.get(idx), json)?.to_owned(),
                        );
                        idx += 1;
                    }
                    "--version" => {
                        idx += 1;
                        version = Some(
                            parse_non_empty_value("--version", rest.get(idx), json)?.to_owned(),
                        );
                        idx += 1;
                    }
                    "--prefix" => {
                        idx += 1;
                        prefix = Some(PathBuf::from(parse_non_empty_value(
                            "--prefix",
                            rest.get(idx),
                            json,
                        )?));
                        idx += 1;
                    }
                    other => {
                        if let Some(val) = other.strip_prefix("--archive=") {
                            if val.trim().is_empty() {
                                return Err(ParseError::new(
                                    "invalid_arguments",
                                    "--archive cannot be empty",
                                    json,
                                ));
                            }
                            archive = Some(PathBuf::from(val));
                        } else if let Some(val) = other.strip_prefix("--sha256=") {
                            if val.trim().is_empty() {
                                return Err(ParseError::new(
                                    "invalid_arguments",
                                    "--sha256 cannot be empty",
                                    json,
                                ));
                            }
                            sha256 = Some(val.to_owned());
                        } else if let Some(val) = other.strip_prefix("--base-url=") {
                            if val.trim().is_empty() {
                                return Err(ParseError::new(
                                    "invalid_arguments",
                                    "--base-url cannot be empty",
                                    json,
                                ));
                            }
                            base_url = Some(val.to_owned());
                        } else if let Some(val) = other.strip_prefix("--version=") {
                            if val.trim().is_empty() {
                                return Err(ParseError::new(
                                    "invalid_arguments",
                                    "--version cannot be empty",
                                    json,
                                ));
                            }
                            version = Some(val.to_owned());
                        } else if let Some(val) = other.strip_prefix("--prefix=") {
                            if val.trim().is_empty() {
                                return Err(ParseError::new(
                                    "invalid_arguments",
                                    "--prefix cannot be empty",
                                    json,
                                ));
                            }
                            prefix = Some(PathBuf::from(val));
                        } else {
                            return Err(ParseError::new(
                                "invalid_arguments",
                                format!(
                                    "unexpected argument '{other}'; usage: goat2 update apply [--archive <path>] [--sha256 <hex>] [--base-url <url>] [--version <ver>] [--prefix <path>] [--stage-only] [--yes]"
                                ),
                                json,
                            ));
                        }
                        idx += 1;
                    }
                }
            }
            if stage_only && yes {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "cannot combine --stage-only with --yes",
                    json,
                ));
            }
            Ok(CliCommand::UpdateApply {
                archive,
                sha256,
                base_url,
                version,
                prefix,
                stage_only,
                yes,
            })
        }
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown update subcommand '{other}'; expected check or apply"),
            json,
        )),
    }
}
