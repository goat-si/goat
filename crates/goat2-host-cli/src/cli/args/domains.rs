//! `goat2 config`, `mcp`, `bot`, `secret` and `schedule` argument parsing.

use super::offline::{flag_value, is_flag};
use super::*;

pub(super) fn parse_config(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "config requires a subcommand: keys | export",
            json,
        ));
    };
    match sub.as_str() {
        "keys" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 config keys",
                    json,
                ));
            }
            Ok(CliCommand::Config(ConfigCommand::Keys))
        }
        "export" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 config export",
                    json,
                ));
            }
            Ok(CliCommand::Config(ConfigCommand::Export))
        }
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown config subcommand '{other}'; expected keys or export"),
            json,
        )),
    }
}

pub(super) fn parse_mcp(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "mcp requires a subcommand: list | get | add | enable | disable | remove",
            json,
        ));
    };
    match sub.as_str() {
        "list" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 mcp list",
                    json,
                ));
            }
            Ok(CliCommand::Mcp(McpCommand::List))
        }
        "get" => parse_single_name_arg(rest, "usage: goat2 mcp get <name>", "server name", json)
            .map(|name| CliCommand::Mcp(McpCommand::Get { name })),
        "enable" => {
            parse_single_name_arg(rest, "usage: goat2 mcp enable <name>", "server name", json)
                .map(|name| CliCommand::Mcp(McpCommand::Enable { name }))
        }
        "disable" => {
            parse_single_name_arg(rest, "usage: goat2 mcp disable <name>", "server name", json)
                .map(|name| CliCommand::Mcp(McpCommand::Disable { name }))
        }
        "remove" => {
            parse_single_name_arg(rest, "usage: goat2 mcp remove <name>", "server name", json)
                .map(|name| CliCommand::Mcp(McpCommand::Remove { name }))
        }
        "add" => parse_mcp_add(rest, json),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!(
                "unknown mcp subcommand '{other}'; expected list, get, add, enable, disable, or remove"
            ),
            json,
        )),
    }
}

pub(super) fn parse_mcp_add(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut name: Option<String> = None;
    let mut stdio: Option<String> = None;
    let mut http: Option<String> = None;
    let mut cmd_args: Vec<String> = Vec::new();
    let mut env: Vec<(String, String)> = Vec::new();
    let mut env_from_env: Vec<(String, String)> = Vec::new();
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut headers_from_env: Vec<(String, String)> = Vec::new();
    let mut disabled = false;

    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--disabled" => {
                disabled = true;
                idx += 1;
            }
            "--stdio" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--stdio requires a command",
                        json,
                    ));
                };
                if stdio.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--stdio may only be specified once",
                        json,
                    ));
                }
                stdio = Some(require_non_empty(val, "--stdio command", json)?);
                idx += 1;
            }
            "--http" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--http requires a URL",
                        json,
                    ));
                };
                if http.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--http may only be specified once",
                        json,
                    ));
                }
                http = Some(require_non_empty(val, "--http URL", json)?);
                idx += 1;
            }
            "--arg" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--arg requires a value",
                        json,
                    ));
                };
                cmd_args.push(val.clone());
                idx += 1;
            }
            "--env" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--env requires KEY=VALUE",
                        json,
                    ));
                };
                env.push(parse_key_value_pair(val, "--env", json)?);
                idx += 1;
            }
            "--env-from-env" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--env-from-env requires KEY or KEY=ENV_VAR",
                        json,
                    ));
                };
                env_from_env.push(parse_env_indirection_pair(
                    val,
                    "--env-from-env",
                    true,
                    json,
                )?);
                idx += 1;
            }
            "--header" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--header requires KEY=VALUE",
                        json,
                    ));
                };
                headers.push(parse_key_value_pair(val, "--header", json)?);
                idx += 1;
            }
            "--header-from-env" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--header-from-env requires HEADER=ENV_VAR",
                        json,
                    ));
                };
                headers_from_env.push(parse_env_indirection_pair(
                    val,
                    "--header-from-env",
                    false,
                    json,
                )?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--stdio=") {
                    if stdio.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--stdio may only be specified once",
                            json,
                        ));
                    }
                    stdio = Some(require_non_empty(val, "--stdio command", json)?);
                } else if let Some(val) = other.strip_prefix("--http=") {
                    if http.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--http may only be specified once",
                            json,
                        ));
                    }
                    http = Some(require_non_empty(val, "--http URL", json)?);
                } else if let Some(val) = other.strip_prefix("--arg=") {
                    cmd_args.push(val.to_owned());
                } else if let Some(val) = other.strip_prefix("--env=") {
                    env.push(parse_key_value_pair(val, "--env", json)?);
                } else if let Some(val) = other.strip_prefix("--env-from-env=") {
                    env_from_env.push(parse_env_indirection_pair(
                        val,
                        "--env-from-env",
                        true,
                        json,
                    )?);
                } else if let Some(val) = other.strip_prefix("--header=") {
                    headers.push(parse_key_value_pair(val, "--header", json)?);
                } else if let Some(val) = other.strip_prefix("--header-from-env=") {
                    headers_from_env.push(parse_env_indirection_pair(
                        val,
                        "--header-from-env",
                        false,
                        json,
                    )?);
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for mcp add: {}", flag_name_only(other)),
                        json,
                    ));
                } else {
                    if name.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "unexpected positional argument for mcp add",
                            json,
                        ));
                    }
                    name = Some(require_non_empty(other, "server name", json)?);
                }
                idx += 1;
            }
        }
    }

    let Some(name) = name else {
        return Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 mcp add <name> (--stdio <cmd> [--arg <arg>...] [--env <K=V>...] | --http <url> [--header <K=V>...]) [--disabled]",
            json,
        ));
    };

    match (stdio, http) {
        (Some(_), Some(_)) => Err(ParseError::new(
            "invalid_arguments",
            "specify either --stdio or --http, not both",
            json,
        )),
        (None, None) => Err(ParseError::new(
            "invalid_arguments",
            "mcp add requires either --stdio <cmd> or --http <url>",
            json,
        )),
        (Some(command), None) => {
            if !headers.is_empty() || !headers_from_env.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "--header and --header-from-env cannot be used with --stdio",
                    json,
                ));
            }
            Ok(CliCommand::Mcp(McpCommand::AddStdio {
                name,
                command,
                args: cmd_args,
                env,
                env_from_env,
                disabled,
            }))
        }
        (None, Some(url)) => {
            if !cmd_args.is_empty() || !env.is_empty() || !env_from_env.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "--arg, --env, and --env-from-env cannot be used with --http",
                    json,
                ));
            }
            Ok(CliCommand::Mcp(McpCommand::AddHttp {
                name,
                url,
                headers,
                headers_from_env,
                disabled,
            }))
        }
    }
}

pub(super) fn parse_bot(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "bot requires a subcommand: list | get | create | update",
            json,
        ));
    };
    match sub.as_str() {
        "list" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 bot list",
                    json,
                ));
            }
            Ok(CliCommand::Bot(BotCommand::List))
        }
        "get" => parse_single_name_arg(rest, "usage: goat2 bot get <bot_id>", "bot id", json)
            .map(|bot_id| CliCommand::Bot(BotCommand::Get { bot_id })),
        "create" => parse_bot_create(rest, json),
        "update" => parse_bot_update(rest, json),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown bot subcommand '{other}'; expected list, get, create, or update"),
            json,
        )),
    }
}

pub(super) fn parse_bot_create(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut name: Option<String> = None;
    let mut provider: Option<String> = None;
    let mut model: Option<String> = None;
    let mut instructions: Option<String> = None;

    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--name" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--name requires a value",
                        json,
                    ));
                };
                name = Some(require_non_empty(val, "bot name", json)?);
                idx += 1;
            }
            "--provider" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--provider requires an instance id",
                        json,
                    ));
                };
                validate_provider_id(val, json)?;
                provider = Some(val.clone());
                idx += 1;
            }
            "--model" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--model requires a value",
                        json,
                    ));
                };
                model = Some(require_non_empty(val, "model", json)?);
                idx += 1;
            }
            "--instructions" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--instructions requires a value",
                        json,
                    ));
                };
                instructions = Some(val.clone());
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--name=") {
                    name = Some(require_non_empty(val, "bot name", json)?);
                } else if let Some(val) = other.strip_prefix("--provider=") {
                    validate_provider_id(val, json)?;
                    provider = Some(val.to_owned());
                } else if let Some(val) = other.strip_prefix("--model=") {
                    model = Some(require_non_empty(val, "model", json)?);
                } else if let Some(val) = other.strip_prefix("--instructions=") {
                    instructions = Some(val.to_owned());
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for bot create: {}", flag_name_only(other)),
                        json,
                    ));
                } else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "usage: goat2 bot create --name <name> [--provider <instance_id>] [--model <model>] [--instructions <text>]",
                        json,
                    ));
                }
                idx += 1;
            }
        }
    }

    let Some(name) = name else {
        return Err(ParseError::new(
            "invalid_arguments",
            "bot create requires --name <name>",
            json,
        ));
    };

    Ok(CliCommand::Bot(BotCommand::Create {
        name,
        provider,
        model,
        instructions,
    }))
}

pub(super) fn parse_bot_update(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut bot_id: Option<String> = None;
    let mut name: Option<String> = None;
    let mut provider: Option<String> = None;
    let mut model: Option<String> = None;
    let mut instructions: Option<String> = None;

    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--name" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--name requires a value",
                        json,
                    ));
                };
                name = Some(require_non_empty(val, "bot name", json)?);
                idx += 1;
            }
            "--provider" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--provider requires an instance id",
                        json,
                    ));
                };
                validate_provider_id(val, json)?;
                provider = Some(val.clone());
                idx += 1;
            }
            "--model" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--model requires a value",
                        json,
                    ));
                };
                model = Some(require_non_empty(val, "model", json)?);
                idx += 1;
            }
            "--instructions" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--instructions requires a value",
                        json,
                    ));
                };
                instructions = Some(val.clone());
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--name=") {
                    name = Some(require_non_empty(val, "bot name", json)?);
                } else if let Some(val) = other.strip_prefix("--provider=") {
                    validate_provider_id(val, json)?;
                    provider = Some(val.to_owned());
                } else if let Some(val) = other.strip_prefix("--model=") {
                    model = Some(require_non_empty(val, "model", json)?);
                } else if let Some(val) = other.strip_prefix("--instructions=") {
                    instructions = Some(val.to_owned());
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for bot update: {}", flag_name_only(other)),
                        json,
                    ));
                } else if bot_id.is_none() {
                    bot_id = Some(require_non_empty(other, "bot id", json)?);
                } else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "usage: goat2 bot update <bot_id> [--name <name>] [--provider <instance_id>] [--model <model>] [--instructions <text>]",
                        json,
                    ));
                }
                idx += 1;
            }
        }
    }

    let Some(bot_id) = bot_id else {
        return Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 bot update <bot_id> [--name <name>] [--provider <instance_id>] [--model <model>] [--instructions <text>]",
            json,
        ));
    };

    if name.is_none() && provider.is_none() && model.is_none() && instructions.is_none() {
        return Err(ParseError::new(
            "invalid_arguments",
            "bot update requires at least one of --name, --provider, --model, or --instructions",
            json,
        ));
    }

    Ok(CliCommand::Bot(BotCommand::Update {
        bot_id,
        name,
        provider,
        model,
        instructions,
    }))
}

pub(super) fn parse_secret(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "secret requires a subcommand: list | set | delete | discover",
            json,
        ));
    };
    match sub.as_str() {
        "list" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 secret list",
                    json,
                ));
            }
            Ok(CliCommand::Secret(SecretCommand::List))
        }
        "delete" => parse_single_name_arg(
            rest,
            "usage: goat2 secret delete <name>",
            "secret name",
            json,
        )
        .map(|name| CliCommand::Secret(SecretCommand::Delete { name })),
        "set" => parse_secret_set(rest, json),
        "discover" => parse_secret_discover(rest, json),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown secret subcommand '{other}'; expected list, set, delete, or discover"),
            json,
        )),
    }
}

fn parse_secret_discover(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let usage = "usage: goat2 secret discover --provider <id> [--vault <name>]";
    let invalid = || ParseError::new("invalid_arguments", usage, json);
    let (mut provider, mut vault) = (None, None);
    let mut at = 0;
    while at < args.len() {
        let (flag, slot) = if is_flag(&args[at], "--provider") {
            ("--provider", &mut provider)
        } else if is_flag(&args[at], "--vault") {
            ("--vault", &mut vault)
        } else {
            return Err(invalid());
        };
        let value = flag_value(args, &mut at, flag).filter(|value| !value.is_empty());
        if slot.is_some() || value.is_none() {
            return Err(invalid());
        }
        *slot = value.map(str::to_owned);
        at += 1;
    }
    let provider = provider.ok_or_else(invalid)?;
    Ok(CliCommand::Secret(SecretCommand::Discover {
        provider,
        vault,
    }))
}

pub(super) fn parse_secret_set(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut name: Option<String> = None;
    let mut use_stdin = false;
    let mut from_env: Option<String> = None;

    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--stdin" => {
                use_stdin = true;
                idx += 1;
            }
            "--from-env" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--from-env requires an environment variable name",
                        json,
                    ));
                };
                reject_flag(val, json)?;
                from_env = Some(require_non_empty(val, "environment variable name", json)?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--from-env=") {
                    from_env = Some(require_non_empty(val, "environment variable name", json)?);
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for secret set: {}", flag_name_only(other)),
                        json,
                    ));
                } else if name.is_none() {
                    name = Some(require_non_empty(other, "secret name", json)?);
                } else {
                    // Never echo a positional argument passed to `secret set`.
                    return Err(ParseError::new(
                        "insecure_secret_argument",
                        "refusing positional secret value; use --stdin or --from-env <ENV_VAR>",
                        json,
                    ));
                }
                idx += 1;
            }
        }
    }

    let Some(name) = name else {
        return Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 secret set <name> (--stdin | --from-env <ENV_VAR>)",
            json,
        ));
    };

    match (use_stdin, from_env) {
        (true, Some(_)) => Err(ParseError::new(
            "invalid_arguments",
            "specify either --stdin or --from-env, not both",
            json,
        )),
        (false, None) => Err(ParseError::new(
            "invalid_arguments",
            "secret set requires --stdin or --from-env <ENV_VAR>",
            json,
        )),
        (true, None) => Ok(CliCommand::Secret(SecretCommand::Set {
            name,
            source: SecretValueSource::Stdin,
        })),
        (false, Some(env_var)) => Ok(CliCommand::Secret(SecretCommand::Set {
            name,
            source: SecretValueSource::FromEnv(env_var),
        })),
    }
}

pub(super) fn parse_schedule(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "schedule requires a subcommand: list | status | run | delete",
            json,
        ));
    };
    match sub.as_str() {
        "list" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 schedule list",
                    json,
                ));
            }
            Ok(CliCommand::Schedule(ScheduleCommand::List))
        }
        "status" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 schedule status",
                    json,
                ));
            }
            Ok(CliCommand::Schedule(ScheduleCommand::Status))
        }
        "run" => parse_single_name_arg(rest, "usage: goat2 schedule run <id>", "schedule id", json)
            .map(|id| CliCommand::Schedule(ScheduleCommand::Run { id })),
        "delete" => parse_single_name_arg(
            rest,
            "usage: goat2 schedule delete <id>",
            "schedule id",
            json,
        )
        .map(|id| CliCommand::Schedule(ScheduleCommand::Delete { id })),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown schedule subcommand '{other}'; expected list, status, run, or delete"),
            json,
        )),
    }
}
