//! Manual argument parser for the `goat2` CLI (matching `config.rs` style).

use std::path::PathBuf;

use goat2_contracts::{AccountProvider, MachineInterest, ProviderCodeMode, UsageLedgerWindow};

use crate::auth::client_tokens::{
    AUTH_STANDARD_CLIENT_SCOPES, ClientTokenMode, SCOPE_ORCHESTRATION_APPROVE, redact_client_tokens,
};
use crate::connect::{
    ConnectCommand, DEFAULT_INVITE_TTL_SECS, MAX_INVITE_TTL_SECS, MIN_INVITE_TTL_SECS,
    validate_join_token, validate_login_url, validate_target_id,
};

use super::service_cmd::{ServicePlatform, validate_label};

/// Top-level usage text printed for `-h` / `--help`.
pub const HELP_TEXT: &str = "\
Usage: goat2 [GLOBAL OPTIONS] <COMMAND>

Global options (may appear anywhere):
  --json                 Emit compact JSON output
  --data-dir <path>      Override the GOAT 2 data directory (default: GOAT2_DATA_DIR or ~/.goat2)
  -h, --help             Show this help message
  -V, --version          Show version information

Commands:
  connect [status]
  connect invite [--ttl <seconds>] [--phone]
  connect join <token_or_code> [--name <name>]
  connect login [--provider google|github|apple] [--login-url <url>] [--no-wait]
  connect logout [--delete-account [--confirm-delete]]
  connect unbind
  connect leave [--force]
  connect revoke <target_id> [--compromised]
  auth client create --label <label> [--mode read-only|approval-required|auto-accept-edits|auto|full-access] [--scope <scope>...] [--ttl <duration>] [--token-only]
  auth client list
  auth client revoke <id>
  settings get [key]
  settings set <key> <value>
  config keys
  config export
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
  machines decommission <node_id> [--dry-run | --confirm <node_id_or_name> | --abort] [--mode wait|fail-if-busy|interrupt] [--wait-timeout <secs>] [--wipe goatData,worktrees,providerAuth,caches] [--no-uninstall] [--no-leave] [--no-forget] [--power-off]
  machines decommissions [node_id]
  computer-use on|off
  computer-use install-driver
  usage [--window today|7d|30d|all] [--refresh]
  service install [--dry-run] [--platform launchd|systemd] [--host-bin <path>] [--label <label>]
  service uninstall [--dry-run] [--platform launchd|systemd] [--label <label>]
  service status [--platform launchd|systemd] [--label <label>]
  update [check] [--version <ver>] [--base-url <url>] [--prefix <path>]
  update apply [--archive <path>] [--sha256 <hex>] [--base-url <url>] [--version <ver>] [--prefix <path>] [--stage-only] [--yes]
  mcp list
  mcp get <name>
  mcp add <name> --stdio <cmd> [--arg <arg>...] [--env-from-env <K[=ENV]>...] [--env <K=V>...] [--disabled]
  mcp add <name> --http <url> [--header-from-env <K=ENV>...] [--header <K=V>...] [--disabled]
  mcp enable <name>
  mcp disable <name>
  mcp remove <name>
  bot list
  bot get <bot_id>
  bot create --name <name> [--provider <instance_id>] [--model <model>] [--instructions <text>]
  bot update <bot_id> [--name <name>] [--provider <instance_id>] [--model <model>] [--instructions <text>]
  secret list
  secret set <name> (--stdin | --from-env <ENV_VAR>)
  secret delete <name>
  schedule list
  schedule status
  schedule run <id>
  schedule delete <id>
  ssh list
  ssh status [host]
  ssh hosts
  ssh add <alias|user@host[:port]> [--user <user>] [--port <port>]
  ssh forget <alias>
  channel list
  channel status
  repl \"<code>\" [--thread <id> | --session <id>] [--timeout <ms>] [--reset]
  repl --file <path> [--thread <id> | --session <id>] [--timeout <ms>] [--reset]
  repl - [--thread <id> | --session <id>] [--timeout <ms>] [--reset]
  repl guide
  slot run [--slot <name>] [--dir <path>] [--max-slots <n>] [--timeout-secs <n>] [--wait-secs <n>] [--env KEY=VAL]... -- <command> [args...]";

/// Arguments for `goat2 slot run`.
#[derive(Clone, PartialEq, Eq)]
pub struct SlotRunArgs {
    pub slot: Option<String>,
    pub dir: Option<PathBuf>,
    pub max_slots: u32,
    pub timeout_secs: u64,
    pub wait_secs: u64,
    pub env: Vec<(String, String)>,
    pub command: Vec<String>,
}

impl std::fmt::Debug for SlotRunArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env_keys: Vec<&str> = self.env.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("SlotRunArgs")
            .field("slot", &self.slot)
            .field("dir", &self.dir)
            .field("max_slots", &self.max_slots)
            .field("timeout_secs", &self.timeout_secs)
            .field("wait_secs", &self.wait_secs)
            .field("env_keys", &env_keys)
            .field("command_len", &self.command.len())
            .finish()
    }
}

/// Parsed CLI invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCli {
    pub json: bool,
    pub data_dir: Option<PathBuf>,
    pub command: CliCommand,
}

/// Subcommands for `goat2 mcp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpCommand {
    List,
    Get {
        name: String,
    },
    AddStdio {
        name: String,
        command: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
        env_from_env: Vec<(String, String)>,
        disabled: bool,
    },
    AddHttp {
        name: String,
        url: String,
        headers: Vec<(String, String)>,
        headers_from_env: Vec<(String, String)>,
        disabled: bool,
    },
    Enable {
        name: String,
    },
    Disable {
        name: String,
    },
    Remove {
        name: String,
    },
}

/// Subcommands for `goat2 bot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotCommand {
    List,
    Get {
        bot_id: String,
    },
    Create {
        name: String,
        provider: Option<String>,
        model: Option<String>,
        instructions: Option<String>,
    },
    Update {
        bot_id: String,
        name: Option<String>,
        provider: Option<String>,
        model: Option<String>,
        instructions: Option<String>,
    },
}

/// Source for reading a secret value without placing it in argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretValueSource {
    Stdin,
    FromEnv(String),
}

/// Subcommands for `goat2 secret`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretCommand {
    List,
    Set {
        name: String,
        source: SecretValueSource,
    },
    Delete {
        name: String,
    },
}

/// Subcommands for `goat2 config`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigCommand {
    Keys,
    Export,
}

/// Subcommands for `goat2 schedule`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleCommand {
    List,
    Status,
    Run { id: String },
    Delete { id: String },
}

/// Subcommands for `goat2 ssh`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SshCommand {
    List,
    Status {
        host: Option<String>,
    },
    /// `goat2 ssh hosts`: the SSH targets Add a machine takes, with where each came from.
    Hosts,
    /// `goat2 ssh add <target> [--user U] [--port N] [--trust <token>]`.
    Add {
        target: String,
        user: Option<String>,
        port: Option<u16>,
        trust: Option<String>,
    },
    /// `goat2 ssh forget <alias>`.
    Forget {
        alias: String,
    },
}

/// Subcommands for `goat2 channel`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelCommand {
    List,
    Status,
}

/// Subcommands for `goat2 auth client`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthClientCommand {
    Create {
        label: String,
        mode: Option<ClientTokenMode>,
        scopes: Option<Vec<String>>,
        ttl_secs: Option<u64>,
        token_only: bool,
    },
    List,
    Revoke {
        id: String,
    },
}

/// Subcommands for `goat2 auth`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthCommand {
    Client(AuthClientCommand),
}

/// Source for JavaScript code executed by `goat2 repl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplSource {
    Inline(String),
    File(PathBuf),
    Stdin,
}

/// Subcommands for `goat2 repl` (alias: `goat2 screen`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplCommand {
    Guide,
    Run {
        source: ReplSource,
        thread_id: Option<String>,
        session_id: Option<String>,
        timeout_ms: Option<u32>,
        reset: bool,
    },
}

/// Supported CLI subcommands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    Help,
    Version,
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
    /// `goat2 machines decommission` (#4437).
    MachinesDecommission(crate::cli::domains::decommission_cmd::DecommissionCli),
    /// `goat2 machines decommissions [node_id]` (#4437).
    MachinesDecommissions {
        node_id: Option<String>,
    },
    ComputerUse {
        enabled: bool,
    },
    /// `goat2 computer-use install-driver`: install the pinned, verified driver locally.
    ComputerUseInstallDriver,
    Usage {
        window: UsageLedgerWindow,
        refresh: bool,
    },
    ServiceInstall {
        dry_run: bool,
        platform: Option<ServicePlatform>,
        host_bin: Option<PathBuf>,
        label: Option<String>,
    },
    ServiceUninstall {
        dry_run: bool,
        platform: Option<ServicePlatform>,
        label: Option<String>,
    },
    ServiceStatus {
        platform: Option<ServicePlatform>,
        label: Option<String>,
    },
    UpdateCheck {
        version: Option<String>,
        base_url: Option<String>,
        prefix: Option<PathBuf>,
    },
    UpdateApply {
        archive: Option<PathBuf>,
        sha256: Option<String>,
        base_url: Option<String>,
        version: Option<String>,
        prefix: Option<PathBuf>,
        stage_only: bool,
        yes: bool,
    },
    SlotRun(SlotRunArgs),
    Connect(ConnectCommand),
    Mcp(McpCommand),
    Bot(BotCommand),
    Secret(SecretCommand),
    Config(ConfigCommand),
    Schedule(ScheduleCommand),
    Ssh(SshCommand),
    Channel(ChannelCommand),
    Auth(AuthCommand),
    Repl(ReplCommand),
}

/// Structured parse failure (never echoes secret-bearing values).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub code: String,
    pub message: String,
    pub json: bool,
    pub exit_code: Option<i32>,
}

impl ParseError {
    pub(crate) fn new(code: impl Into<String>, message: impl Into<String>, json: bool) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            json,
            exit_code: None,
        }
    }

    fn with_exit_code(
        code: impl Into<String>,
        message: impl Into<String>,
        json: bool,
        exit_code: i32,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            json,
            exit_code: Some(exit_code),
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
    let mut after_dd: Option<Vec<String>> = None;
    let mut idx = 0;

    while idx < raw.len() {
        let arg = &raw[idx];
        if let Some(trailing) = after_dd.as_mut() {
            trailing.push(arg.clone());
            idx += 1;
            continue;
        }
        match arg.as_str() {
            "--" => {
                after_dd = Some(Vec::new());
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

    let command = parse_command(&rest, after_dd.as_deref(), json)?;
    Ok(ParsedCli {
        json,
        data_dir,
        command,
    })
}

fn parse_command(
    rest: &[String],
    after_dd: Option<&[String]>,
    json: bool,
) -> Result<CliCommand, ParseError> {
    if after_dd.is_none()
        && let Some((head, tail)) = rest.split_first()
        && matches!(head.as_str(), "-V" | "--version")
    {
        if !tail.is_empty() {
            return Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 [--json] [-V | --version]",
                json,
            ));
        }
        return Ok(CliCommand::Version);
    }

    if let Some((head, tail)) = rest.split_first()
        && head == "slot"
    {
        return parse_slot(tail, after_dd, json);
    }

    if let Some((head, tail)) = rest.split_first()
        && matches!(head.as_str(), "repl" | "screen")
    {
        return parse_repl(tail, after_dd, json);
    }

    let mut combined: Vec<String> =
        Vec::with_capacity(rest.len() + after_dd.map_or(0, <[String]>::len));
    combined.extend_from_slice(rest);
    if let Some(trailing) = after_dd {
        combined.extend_from_slice(trailing);
    }

    let Some((head, tail)) = combined.split_first() else {
        return Err(ParseError::new(
            "missing_command",
            "missing subcommand; run `goat2 --help` for usage",
            json,
        ));
    };

    match head.as_str() {
        "connect" => parse_connect(tail, json),
        "auth" => parse_auth(tail, json),
        "settings" => parse_settings(tail, json),
        "config" => parse_config(tail, json),
        "provider" | "providers" => parse_provider(tail, json),
        "machines" | "machine" => parse_machines(tail, json),
        "computer-use" => parse_computer_use(tail, json),
        "usage" => parse_usage(tail, json),
        "service" => parse_service(tail, json),
        "update" => parse_update(tail, json),
        "slot" => parse_slot(tail, None, json),
        "mcp" => parse_mcp(tail, json),
        "bot" | "bots" => parse_bot(tail, json),
        "secret" | "secrets" => parse_secret(tail, json),
        "schedule" | "schedules" => parse_schedule(tail, json),
        "ssh" => parse_ssh(tail, json),
        "channel" | "channels" => parse_channel(tail, json),
        other if other.starts_with('-') => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown option: {}", flag_name_only(other)),
            json,
        )),
        other => Err(ParseError::new(
            "unknown_command",
            format!("unknown command '{other}'; run `goat2 --help` for usage"),
            json,
        )),
    }
}

fn parse_connect(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Ok(CliCommand::Connect(ConnectCommand::Status));
    };
    match sub.as_str() {
        "status" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 connect status",
                    json,
                ));
            }
            Ok(CliCommand::Connect(ConnectCommand::Status))
        }
        "invite" => parse_connect_invite(rest, json),
        "join" => parse_connect_join(rest, json),
        "login" => parse_connect_login(rest, json),
        "logout" => parse_connect_logout(rest, json),
        "unbind" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 connect unbind",
                    json,
                ));
            }
            Ok(CliCommand::Connect(ConnectCommand::Unbind))
        }
        "leave" => parse_connect_leave(rest, json),
        "revoke" => parse_connect_revoke(rest, json),
        "redeem" => parse_connect_redeem(rest, json),
        other if other.starts_with('-') => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown option for connect: {other}"),
            json,
        )),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!(
                "unknown connect subcommand '{other}'; expected status, invite, join, login, logout, unbind, leave, revoke, or redeem"
            ),
            json,
        )),
    }
}

fn parse_ttl_secs(raw: &str, json: bool) -> Result<u64, ParseError> {
    let ttl: u64 = raw.parse().map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            format!(
                "invalid --ttl value; expected an integer between {MIN_INVITE_TTL_SECS} and {MAX_INVITE_TTL_SECS}"
            ),
            json,
        )
    })?;
    if !(MIN_INVITE_TTL_SECS..=MAX_INVITE_TTL_SECS).contains(&ttl) {
        return Err(ParseError::new(
            "invalid_arguments",
            format!(
                "--ttl must be between {MIN_INVITE_TTL_SECS} and {MAX_INVITE_TTL_SECS} seconds"
            ),
            json,
        ));
    }
    Ok(ttl)
}

fn parse_connect_invite(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut ttl_secs = DEFAULT_INVITE_TTL_SECS;
    let mut ttl_explicit = false;
    let mut phone = false;
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--phone" => {
                phone = true;
                idx += 1;
            }
            "--ttl" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--ttl requires a number of seconds",
                        json,
                    ));
                };
                ttl_secs = parse_ttl_secs(val, json)?;
                ttl_explicit = true;
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--ttl=") {
                    ttl_secs = parse_ttl_secs(val, json)?;
                    ttl_explicit = true;
                    idx += 1;
                } else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "usage: goat2 connect invite [--ttl <seconds>] [--phone]",
                        json,
                    ));
                }
            }
        }
    }
    if phone && ttl_explicit {
        return Err(ParseError::new(
            "invalid_arguments",
            "--ttl cannot be combined with --phone (phone pairing invites use a host-managed TTL)",
            json,
        ));
    }
    Ok(CliCommand::Connect(ConnectCommand::Invite {
        ttl_secs,
        phone,
    }))
}

fn parse_connect_join(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut token: Option<String> = None;
    let mut name: Option<String> = None;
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
                name = Some(validate_machine_name(val, json)?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--name=") {
                    name = Some(validate_machine_name(val, json)?);
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for connect join: {other}"),
                        json,
                    ));
                } else {
                    if token.is_some() {
                        // Never echo extra positional tokens in parse errors.
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "usage: goat2 connect join <token_or_code> [--name <name>]",
                            json,
                        ));
                    }
                    // Validate without echoing the raw secret token.
                    validate_join_token(other)
                        .map_err(|msg| ParseError::new("invalid_join_token", msg, json))?;
                    token = Some(other.to_owned());
                }
                idx += 1;
            }
        }
    }
    let Some(token) = token else {
        return Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 connect join <token_or_code> [--name <name>]",
            json,
        ));
    };
    Ok(CliCommand::Connect(ConnectCommand::Join { token, name }))
}

fn parse_provider_arg(raw: &str, json: bool) -> Result<AccountProvider, ParseError> {
    raw.parse::<AccountProvider>()
        .map_err(|msg| ParseError::new("invalid_provider", msg, json))
}

fn parse_connect_login(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut provider = AccountProvider::Google;
    let mut login_url: Option<String> = None;
    let mut wait = true;
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--no-wait" => {
                wait = false;
                idx += 1;
            }
            "--wait" => {
                wait = true;
                idx += 1;
            }
            "--provider" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--provider requires one of: google, github, apple",
                        json,
                    ));
                };
                provider = parse_provider_arg(val, json)?;
                idx += 1;
            }
            "--login-url" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--login-url requires a URL",
                        json,
                    ));
                };
                login_url = Some(
                    validate_login_url(val)
                        .map_err(|msg| ParseError::new("invalid_login_url", msg, json))?,
                );
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--provider=") {
                    provider = parse_provider_arg(val, json)?;
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--login-url=") {
                    login_url = Some(
                        validate_login_url(val)
                            .map_err(|msg| ParseError::new("invalid_login_url", msg, json))?,
                    );
                    idx += 1;
                } else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "usage: goat2 connect login [--provider google|github|apple] [--login-url <url>] [--no-wait]",
                        json,
                    ));
                }
            }
        }
    }
    Ok(CliCommand::Connect(ConnectCommand::Login {
        provider,
        login_url,
        wait,
    }))
}

fn parse_connect_redeem(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut code: Option<String> = None;
    let mut login_url: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--login-url" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--login-url requires a URL",
                        json,
                    ));
                };
                login_url = Some(
                    validate_login_url(val)
                        .map_err(|msg| ParseError::new("invalid_login_url", msg, json))?,
                );
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--login-url=") {
                    login_url = Some(
                        validate_login_url(val)
                            .map_err(|msg| ParseError::new("invalid_login_url", msg, json))?,
                    );
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for connect redeem: {other}"),
                        json,
                    ));
                } else {
                    if code.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "usage: goat2 connect redeem <GOAT-XXXX-XXXX> [--login-url <url>]",
                            json,
                        ));
                    }
                    let Some(normalized) = goat2_contracts::normalize_early_access_code(other)
                    else {
                        // Never echo raw invite code input in parse errors.
                        return Err(ParseError::new(
                            "invalid_early_access_code",
                            "invalid early-access invite code; expected GOAT-XXXX-XXXX",
                            json,
                        ));
                    };
                    code = Some(normalized);
                }
                idx += 1;
            }
        }
    }
    let Some(code) = code else {
        return Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 connect redeem <GOAT-XXXX-XXXX> [--login-url <url>]",
            json,
        ));
    };
    Ok(CliCommand::Connect(ConnectCommand::Redeem {
        code,
        login_url,
    }))
}

fn parse_connect_logout(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut delete_account = false;
    let mut confirm_delete = false;
    for arg in args {
        match arg.as_str() {
            "--delete-account" => delete_account = true,
            "--confirm-delete" => confirm_delete = true,
            _ => {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 connect logout [--delete-account [--confirm-delete]]",
                    json,
                ));
            }
        }
    }
    if confirm_delete && !delete_account {
        return Err(ParseError::new(
            "invalid_arguments",
            "--confirm-delete is only valid with --delete-account",
            json,
        ));
    }
    Ok(CliCommand::Connect(ConnectCommand::Logout {
        delete_account,
        confirm_delete,
    }))
}

fn parse_connect_leave(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut force = false;
    for arg in args {
        if arg == "--force" {
            force = true;
        } else {
            return Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 connect leave [--force]",
                json,
            ));
        }
    }
    Ok(CliCommand::Connect(ConnectCommand::Leave { force }))
}

fn parse_connect_revoke(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut target_id: Option<String> = None;
    let mut compromised = false;
    for arg in args {
        if arg == "--compromised" {
            compromised = true;
        } else if arg.starts_with('-') {
            return Err(ParseError::new(
                "invalid_arguments",
                format!("unknown option for connect revoke: {arg}"),
                json,
            ));
        } else if target_id.is_none() {
            let valid = validate_target_id(arg)
                .map_err(|msg| ParseError::new("invalid_target_id", msg, json))?;
            target_id = Some(valid);
        } else {
            return Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 connect revoke <target_id> [--compromised]",
                json,
            ));
        }
    }
    let Some(target_id) = target_id else {
        return Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 connect revoke <target_id> [--compromised]",
            json,
        ));
    };
    Ok(CliCommand::Connect(ConnectCommand::Revoke {
        target_id,
        compromised,
    }))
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
            "machines requires a subcommand: status | connect | trust | forget | decommission | decommissions",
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
        other => Err(ParseError::new(
            "invalid_arguments",
            format!(
                "unknown machines subcommand '{other}'; expected status, connect, trust, forget, decommission, or decommissions"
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
            "install-driver" => Ok(CliCommand::ComputerUseInstallDriver),
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 computer-use on|off|install-driver",
                json,
            )),
        },
        _ => Err(ParseError::new(
            "invalid_arguments",
            "usage: goat2 computer-use on|off|install-driver",
            json,
        )),
    }
}

fn parse_usage_window(raw: &str, json: bool) -> Result<UsageLedgerWindow, ParseError> {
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

fn parse_usage(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

fn parse_platform_arg(raw: &str, json: bool) -> Result<ServicePlatform, ParseError> {
    ServicePlatform::parse(raw).ok_or_else(|| {
        ParseError::new(
            "invalid_arguments",
            format!("invalid --platform value '{raw}'; expected launchd or systemd"),
            json,
        )
    })
}

fn parse_service_label(raw: &str, json: bool) -> Result<String, ParseError> {
    validate_label(raw).map_err(|msg| ParseError::new("invalid_arguments", msg, json))
}

fn parse_non_empty_value<'a>(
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

fn parse_service(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

fn parse_update(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

fn parse_config(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

fn parse_mcp(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

fn parse_mcp_add(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

fn parse_bot(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

fn parse_bot_create(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

fn parse_bot_update(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

fn parse_secret(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "secret requires a subcommand: list | set | delete",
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
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown secret subcommand '{other}'; expected list, set, or delete"),
            json,
        )),
    }
}

fn parse_secret_set(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

fn parse_schedule(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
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

fn parse_ssh(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "ssh requires a subcommand: list | status | hosts | add | forget",
            json,
        ));
    };
    match sub.as_str() {
        "list" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 ssh list",
                    json,
                ));
            }
            Ok(CliCommand::Ssh(SshCommand::List))
        }
        "status" => match rest {
            [] => Ok(CliCommand::Ssh(SshCommand::Status { host: None })),
            [host] => {
                reject_flag(host, json)?;
                let host = require_non_empty(host, "host", json)?;
                Ok(CliCommand::Ssh(SshCommand::Status { host: Some(host) }))
            }
            _ => Err(ParseError::new(
                "invalid_arguments",
                "usage: goat2 ssh status [host]",
                json,
            )),
        },
        "hosts" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 ssh hosts",
                    json,
                ));
            }
            Ok(CliCommand::Ssh(SshCommand::Hosts))
        }
        "add" => parse_ssh_add(rest, json),
        "forget" => parse_single_name_arg(rest, "usage: goat2 ssh forget <alias>", "alias", json)
            .and_then(|alias| ssh_text(alias, "alias", 256, json))
            .map(|alias| CliCommand::Ssh(SshCommand::Forget { alias })),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!(
                "unknown ssh subcommand '{other}'; expected list, status, hosts, add or forget"
            ),
            json,
        )),
    }
}

const SSH_ADD_USAGE: &str =
    "usage: goat2 ssh add <alias|user@host[:port]> [--user <user>] [--port <port>]";

/// A target, user or alias as `ssh_connect` takes it: 1..=max characters, no control character.
fn ssh_text(value: String, label: &str, max: usize, json: bool) -> Result<String, ParseError> {
    if value.trim().is_empty() || value.chars().count() > max || value.chars().any(char::is_control)
    {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("{label} must be 1 to {max} characters without control characters"),
            json,
        ));
    }
    Ok(value)
}

fn parse_ssh_add(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let usage = || ParseError::new("invalid_arguments", SSH_ADD_USAGE, json);
    let (mut target, mut user, mut port, mut trust) = (None, None, None, None);
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        let slot = match flag {
            "--user" => &mut user,
            "--port" => &mut port,
            "--trust" => &mut trust,
            _ if arg.starts_with('-') => {
                return Err(ParseError::new(
                    "invalid_arguments",
                    format!(
                        "unexpected option: {}; {SSH_ADD_USAGE}",
                        flag_name_only(arg)
                    ),
                    json,
                ));
            }
            _ => {
                if target.is_some() {
                    return Err(usage());
                }
                target = Some(ssh_text(arg.clone(), "target", 256, json)?);
                continue;
            }
        };
        let value = match inline {
            Some(value) => value,
            None => iter
                .next()
                .filter(|v| !v.starts_with('-'))
                .cloned()
                .ok_or_else(usage)?,
        };
        if slot.replace(value).is_some() {
            return Err(ParseError::new(
                "invalid_arguments",
                format!("{flag} given more than once"),
                json,
            ));
        }
    }
    let target = target.ok_or_else(usage)?;
    let user = user.map(|u| ssh_text(u, "--user", 64, json)).transpose()?;
    let port = port
        .map(|p| match p.parse::<u16>() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err(ParseError::new(
                "invalid_arguments",
                "--port must be 1 to 65535",
                json,
            )),
        })
        .transpose()?;
    let trust = trust
        .map(|t| {
            let ok = (16..=128).contains(&t.len())
                && t.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
            if ok {
                Ok(t)
            } else {
                Err(ParseError::new(
                    "invalid_arguments",
                    "--trust takes the trustToken a needs_trust result printed",
                    json,
                ))
            }
        })
        .transpose()?;
    Ok(CliCommand::Ssh(SshCommand::Add {
        target,
        user,
        port,
        trust,
    }))
}

fn parse_channel(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "channel requires a subcommand: list | status",
            json,
        ));
    };
    match sub.as_str() {
        "list" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 channel list",
                    json,
                ));
            }
            Ok(CliCommand::Channel(ChannelCommand::List))
        }
        "status" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 channel status",
                    json,
                ));
            }
            Ok(CliCommand::Channel(ChannelCommand::Status))
        }
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown channel subcommand '{other}'; expected list or status"),
            json,
        )),
    }
}

fn parse_auth(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "auth requires a subcommand: client",
            json,
        ));
    };
    match sub.as_str() {
        "client" => parse_auth_client(rest, json),
        other if other.starts_with('-') => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown option for auth: {}", flag_name_only(other)),
            json,
        )),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown auth subcommand '{other}'; expected client"),
            json,
        )),
    }
}

fn parse_auth_client(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "auth client requires a subcommand: create | list | revoke",
            json,
        ));
    };
    match sub.as_str() {
        "create" => parse_auth_client_create(rest, json),
        "list" => {
            if !rest.is_empty() {
                return Err(ParseError::new(
                    "invalid_arguments",
                    "usage: goat2 auth client list",
                    json,
                ));
            }
            Ok(CliCommand::Auth(AuthCommand::Client(
                AuthClientCommand::List,
            )))
        }
        "revoke" => parse_single_name_arg(
            rest,
            "usage: goat2 auth client revoke <id>",
            "client token id",
            json,
        )
        .map(|id| CliCommand::Auth(AuthCommand::Client(AuthClientCommand::Revoke { id }))),
        other if other.starts_with('-') => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown option for auth client: {}", flag_name_only(other)),
            json,
        )),
        other => Err(ParseError::new(
            "invalid_arguments",
            format!("unknown auth client subcommand '{other}'; expected create, list, or revoke"),
            json,
        )),
    }
}

fn parse_auth_client_create(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let mut label_flag: Option<String> = None;
    let mut name_flag: Option<String> = None;
    let mut mode_flag: Option<ClientTokenMode> = None;
    let mut ceiling_flag: Option<ClientTokenMode> = None;
    let mut scopes: Vec<String> = Vec::new();
    let mut ttl_secs: Option<u64> = None;
    let mut token_only = false;

    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "--token-only" => {
                token_only = true;
                idx += 1;
            }
            "--label" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--label requires a value",
                        json,
                    ));
                };
                if label_flag.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--label may only be specified once",
                        json,
                    ));
                }
                label_flag = Some(require_non_empty(val, "client token label", json)?);
                idx += 1;
            }
            "--name" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--name requires a value",
                        json,
                    ));
                };
                if name_flag.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--name may only be specified once",
                        json,
                    ));
                }
                name_flag = Some(require_non_empty(val, "client token label", json)?);
                idx += 1;
            }
            "--mode" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--mode requires one of: read-only, approval-required, auto-accept-edits, auto, full-access",
                        json,
                    ));
                };
                if mode_flag.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--mode may only be specified once",
                        json,
                    ));
                }
                mode_flag = Some(parse_auth_client_mode(val, "--mode", json)?);
                idx += 1;
            }
            "--runtime-mode-ceiling" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--runtime-mode-ceiling requires one of: read-only, approval-required, auto-accept-edits, auto, full-access",
                        json,
                    ));
                };
                if ceiling_flag.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--runtime-mode-ceiling may only be specified once",
                        json,
                    ));
                }
                ceiling_flag = Some(parse_auth_client_mode(val, "--runtime-mode-ceiling", json)?);
                idx += 1;
            }
            "--scope" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--scope requires a scope value",
                        json,
                    ));
                };
                scopes.push(parse_auth_client_scope(val, json)?);
                idx += 1;
            }
            "--ttl" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--ttl requires a duration (e.g. 30s, 15m, 24h, 30d, 90d)",
                        json,
                    ));
                };
                if ttl_secs.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--ttl may only be specified once",
                        json,
                    ));
                }
                ttl_secs = Some(parse_client_token_ttl_secs(val, json)?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--label=") {
                    if label_flag.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--label may only be specified once",
                            json,
                        ));
                    }
                    label_flag = Some(require_non_empty(val, "client token label", json)?);
                } else if let Some(val) = other.strip_prefix("--name=") {
                    if name_flag.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--name may only be specified once",
                            json,
                        ));
                    }
                    name_flag = Some(require_non_empty(val, "client token label", json)?);
                } else if let Some(val) = other.strip_prefix("--mode=") {
                    if mode_flag.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--mode may only be specified once",
                            json,
                        ));
                    }
                    mode_flag = Some(parse_auth_client_mode(val, "--mode", json)?);
                } else if let Some(val) = other.strip_prefix("--runtime-mode-ceiling=") {
                    if ceiling_flag.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--runtime-mode-ceiling may only be specified once",
                            json,
                        ));
                    }
                    ceiling_flag =
                        Some(parse_auth_client_mode(val, "--runtime-mode-ceiling", json)?);
                } else if let Some(val) = other.strip_prefix("--scope=") {
                    scopes.push(parse_auth_client_scope(val, json)?);
                } else if let Some(val) = other.strip_prefix("--ttl=") {
                    if ttl_secs.is_some() {
                        return Err(ParseError::new(
                            "invalid_arguments",
                            "--ttl may only be specified once",
                            json,
                        ));
                    }
                    ttl_secs = Some(parse_client_token_ttl_secs(val, json)?);
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!(
                            "unknown option for auth client create: {}",
                            flag_name_only(other)
                        ),
                        json,
                    ));
                } else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "usage: goat2 auth client create --label <label> [--mode read-only|approval-required|auto-accept-edits|auto|full-access] [--scope <scope>...] [--ttl <duration>] [--token-only]",
                        json,
                    ));
                }
                idx += 1;
            }
        }
    }

    let label = match (label_flag, name_flag) {
        (Some(_), Some(_)) => {
            return Err(ParseError::new(
                "invalid_arguments",
                "specify either --label or --name, not both",
                json,
            ));
        }
        (Some(label), None) | (None, Some(label)) => label,
        (None, None) => {
            return Err(ParseError::new(
                "invalid_arguments",
                "auth client create requires --label <label>",
                json,
            ));
        }
    };

    let mode = match (mode_flag, ceiling_flag) {
        (Some(_), Some(_)) => {
            return Err(ParseError::new(
                "invalid_arguments",
                "specify either --mode or --runtime-mode-ceiling, not both",
                json,
            ));
        }
        (Some(mode), None) | (None, Some(mode)) => Some(mode),
        (None, None) => None,
    };

    if token_only && json {
        return Err(ParseError::new(
            "invalid_arguments",
            "cannot combine --token-only with --json",
            json,
        ));
    }

    Ok(CliCommand::Auth(AuthCommand::Client(
        AuthClientCommand::Create {
            label,
            mode,
            scopes: if scopes.is_empty() {
                None
            } else {
                Some(scopes)
            },
            ttl_secs,
            token_only,
        },
    )))
}

fn parse_auth_client_mode(
    raw: &str,
    flag: &str,
    json: bool,
) -> Result<ClientTokenMode, ParseError> {
    ClientTokenMode::parse(raw).map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            format!(
                "invalid {flag} value '{}'; expected read-only, approval-required, auto-accept-edits, auto, or full-access",
                redact_client_tokens(raw.trim())
            ),
            json,
        )
    })
}

fn parse_auth_client_scope(raw: &str, json: bool) -> Result<String, ParseError> {
    let trimmed = raw.trim();
    let allowed =
        trimmed == SCOPE_ORCHESTRATION_APPROVE || AUTH_STANDARD_CLIENT_SCOPES.contains(&trimmed);
    if !allowed {
        return Err(ParseError::new(
            "invalid_arguments",
            format!(
                "invalid --scope value '{}'; expected a valid client scope",
                redact_client_tokens(trimmed)
            ),
            json,
        ));
    }
    Ok(trimmed.to_owned())
}

fn parse_client_token_ttl_secs(raw: &str, json: bool) -> Result<u64, ParseError> {
    const MAX_TTL_SECS: u64 = 3650 * 86_400;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ParseError::new(
            "invalid_arguments",
            "invalid --ttl value; expected a positive duration such as 30s, 15m, 24h, 30d, or seconds",
            json,
        ));
    }
    let (num_str, multiplier): (&str, u64) = match trimmed.as_bytes().last().copied() {
        Some(b's') => (&trimmed[..trimmed.len() - 1], 1),
        Some(b'm') => (&trimmed[..trimmed.len() - 1], 60),
        Some(b'h') => (&trimmed[..trimmed.len() - 1], 3_600),
        Some(b'd') => (&trimmed[..trimmed.len() - 1], 86_400),
        Some(b) if b.is_ascii_digit() => (trimmed, 1),
        _ => {
            return Err(ParseError::new(
                "invalid_arguments",
                "invalid --ttl value; expected a positive duration such as 30s, 15m, 24h, 30d, or seconds",
                json,
            ));
        }
    };
    if num_str.is_empty() || !num_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ParseError::new(
            "invalid_arguments",
            "invalid --ttl value; expected a positive duration such as 30s, 15m, 24h, 30d, or seconds",
            json,
        ));
    }
    let count: u64 = num_str.parse().map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            "invalid --ttl value; duration is out of range",
            json,
        )
    })?;
    let secs = count.checked_mul(multiplier).ok_or_else(|| {
        ParseError::new(
            "invalid_arguments",
            "invalid --ttl value; duration is out of range",
            json,
        )
    })?;
    if secs == 0 {
        return Err(ParseError::new(
            "invalid_arguments",
            "--ttl must be greater than zero",
            json,
        ));
    }
    if secs > MAX_TTL_SECS {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("--ttl must be at most 3650d ({MAX_TTL_SECS} seconds)"),
            json,
        ));
    }
    Ok(secs)
}

fn flag_name_only(arg: &str) -> &str {
    arg.split_once('=').map_or(arg, |(flag, _)| flag)
}

fn require_non_empty(raw: &str, label: &str, json: bool) -> Result<String, ParseError> {
    if raw.trim().is_empty() {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("{label} cannot be empty"),
            json,
        ));
    }
    Ok(raw.to_owned())
}

fn parse_single_name_arg(
    rest: &[String],
    usage: &str,
    label: &str,
    json: bool,
) -> Result<String, ParseError> {
    match rest {
        [value] => {
            reject_flag(value, json)?;
            require_non_empty(value, label, json)
        }
        _ => Err(ParseError::new("invalid_arguments", usage, json)),
    }
}

fn parse_key_value_pair(raw: &str, flag: &str, json: bool) -> Result<(String, String), ParseError> {
    let Some((key, value)) = raw.split_once('=') else {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("{flag} expects KEY=VALUE"),
            json,
        ));
    };
    if key.trim().is_empty() {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("{flag} key cannot be empty"),
            json,
        ));
    }
    Ok((key.to_owned(), value.to_owned()))
}

fn parse_env_indirection_pair(
    raw: &str,
    flag: &str,
    allow_shorthand: bool,
    json: bool,
) -> Result<(String, String), ParseError> {
    if let Some((key, env_var)) = raw.split_once('=') {
        if key.trim().is_empty() {
            return Err(ParseError::new(
                "invalid_arguments",
                format!("{flag} key cannot be empty"),
                json,
            ));
        }
        if env_var.trim().is_empty() {
            return Err(ParseError::new(
                "invalid_arguments",
                format!("{flag} environment variable name cannot be empty"),
                json,
            ));
        }
        return Ok((key.to_owned(), env_var.to_owned()));
    }
    if allow_shorthand {
        if raw.trim().is_empty() {
            return Err(ParseError::new(
                "invalid_arguments",
                format!("{flag} key cannot be empty"),
                json,
            ));
        }
        return Ok((raw.to_owned(), raw.to_owned()));
    }
    Err(ParseError::new(
        "invalid_arguments",
        format!("{flag} expects HEADER=ENV_VAR"),
        json,
    ))
}

fn reject_flag(arg: &str, json: bool) -> Result<(), ParseError> {
    if arg.starts_with('-') {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("unexpected option: {}", flag_name_only(arg)),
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

fn parse_slot(
    args: &[String],
    after_dd: Option<&[String]>,
    json: bool,
) -> Result<CliCommand, ParseError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(ParseError::new(
            "invalid_arguments",
            "slot requires a subcommand: run",
            json,
        ));
    };
    if sub != "run" {
        return Err(ParseError::new(
            "invalid_arguments",
            format!("unknown slot subcommand '{sub}'; expected run"),
            json,
        ));
    }

    let mut slot: Option<String> = None;
    let mut dir: Option<PathBuf> = None;
    let mut max_slots = super::slot::DEFAULT_MAX_SLOTS;
    let mut timeout_secs = super::slot::DEFAULT_TIMEOUT_SECS;
    let mut wait_secs = super::slot::DEFAULT_WAIT_SECS;
    let mut env: Vec<(String, String)> = Vec::new();
    let mut inline_command: Vec<String> = Vec::new();

    let mut idx = 0;
    while idx < rest.len() {
        let arg = &rest[idx];
        match arg.as_str() {
            "--slot" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--slot requires a slot name",
                        json,
                    ));
                };
                slot = Some(parse_slot_name(val, json)?);
                idx += 1;
            }
            "--dir" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--dir requires a directory path",
                        json,
                    ));
                };
                dir = Some(parse_slot_dir(val, json)?);
                idx += 1;
            }
            "--max-slots" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--max-slots requires a number between 1 and 64",
                        json,
                    ));
                };
                max_slots = parse_max_slots(val, json)?;
                idx += 1;
            }
            "--timeout-secs" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--timeout-secs requires a number between 1 and 86400",
                        json,
                    ));
                };
                timeout_secs = parse_timeout_secs(val, json)?;
                idx += 1;
            }
            "--wait-secs" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--wait-secs requires a number between 0 and 3600",
                        json,
                    ));
                };
                wait_secs = parse_wait_secs(val, json)?;
                idx += 1;
            }
            "--env" => {
                idx += 1;
                let Some(val) = rest.get(idx) else {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "--env requires a KEY=VALUE pair",
                        json,
                    ));
                };
                env.push(parse_env_pair(val, json)?);
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--slot=") {
                    slot = Some(parse_slot_name(val, json)?);
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--dir=") {
                    dir = Some(parse_slot_dir(val, json)?);
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--max-slots=") {
                    max_slots = parse_max_slots(val, json)?;
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--timeout-secs=") {
                    timeout_secs = parse_timeout_secs(val, json)?;
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--wait-secs=") {
                    wait_secs = parse_wait_secs(val, json)?;
                    idx += 1;
                } else if let Some(val) = other.strip_prefix("--env=") {
                    env.push(parse_env_pair(val, json)?);
                    idx += 1;
                } else if other.starts_with('-') {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!("unknown option for slot run: {other}"),
                        json,
                    ));
                } else if after_dd.is_some() {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        "unexpected positional argument before --; place the command after --",
                        json,
                    ));
                } else {
                    inline_command.extend_from_slice(&rest[idx..]);
                    break;
                }
            }
        }
    }

    let command: Vec<String> = match after_dd {
        Some(cmd) => cmd.to_vec(),
        None => inline_command,
    };

    if command.is_empty() || command[0].is_empty() {
        return Err(ParseError::new(
            "invalid_arguments",
            "slot run requires a command after --; usage: goat2 slot run [OPTIONS] -- <command> [args...]",
            json,
        ));
    }
    if command.iter().any(|part| part.contains('\0')) {
        return Err(ParseError::new(
            "invalid_arguments",
            "slot run command arguments must not contain NUL bytes",
            json,
        ));
    }

    Ok(CliCommand::SlotRun(SlotRunArgs {
        slot,
        dir,
        max_slots,
        timeout_secs,
        wait_secs,
        env,
        command,
    }))
}

fn parse_slot_name(raw: &str, json: bool) -> Result<String, ParseError> {
    if !super::slot::validate_slot_name(raw) {
        return Err(ParseError::new(
            "invalid_slot_name",
            "invalid --slot name: must be 1-64 safe characters (A-Z, a-z, 0-9, '-', '_', '.') without '..' or path separators",
            json,
        ));
    }
    Ok(raw.to_owned())
}

fn parse_slot_dir(raw: &str, json: bool) -> Result<PathBuf, ParseError> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(ParseError::new(
            "invalid_arguments",
            "--dir must be a non-empty path without NUL bytes",
            json,
        ));
    }
    Ok(PathBuf::from(raw))
}

fn parse_max_slots(raw: &str, json: bool) -> Result<u32, ParseError> {
    let n = raw.parse::<u32>().map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            format!(
                "--max-slots must be an integer between 1 and {}",
                super::slot::MAX_SLOTS_LIMIT
            ),
            json,
        )
    })?;
    if !(1..=super::slot::MAX_SLOTS_LIMIT).contains(&n) {
        return Err(ParseError::new(
            "invalid_arguments",
            format!(
                "--max-slots must be between 1 and {}",
                super::slot::MAX_SLOTS_LIMIT
            ),
            json,
        ));
    }
    Ok(n)
}

fn parse_timeout_secs(raw: &str, json: bool) -> Result<u64, ParseError> {
    let n = raw.parse::<u64>().map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            format!(
                "--timeout-secs must be an integer between 1 and {}",
                super::slot::MAX_TIMEOUT_SECS
            ),
            json,
        )
    })?;
    if !(1..=super::slot::MAX_TIMEOUT_SECS).contains(&n) {
        return Err(ParseError::new(
            "invalid_arguments",
            format!(
                "--timeout-secs must be between 1 and {}",
                super::slot::MAX_TIMEOUT_SECS
            ),
            json,
        ));
    }
    Ok(n)
}

fn parse_wait_secs(raw: &str, json: bool) -> Result<u64, ParseError> {
    let n = raw.parse::<u64>().map_err(|_| {
        ParseError::new(
            "invalid_arguments",
            format!(
                "--wait-secs must be an integer between 0 and {}",
                super::slot::MAX_WAIT_SECS
            ),
            json,
        )
    })?;
    if n > super::slot::MAX_WAIT_SECS {
        return Err(ParseError::new(
            "invalid_arguments",
            format!(
                "--wait-secs must be between 0 and {}",
                super::slot::MAX_WAIT_SECS
            ),
            json,
        ));
    }
    Ok(n)
}

fn parse_env_pair(raw: &str, json: bool) -> Result<(String, String), ParseError> {
    // Never echo raw values in parse errors so secret environment values cannot leak.
    let Some((key, value)) = raw.split_once('=') else {
        return Err(ParseError::new(
            "invalid_arguments",
            "--env must be in KEY=VALUE format",
            json,
        ));
    };
    if !super::slot::validate_env_key(key) {
        return Err(ParseError::new(
            "invalid_arguments",
            "--env key must start with an ASCII letter or '_' and contain only ASCII letters, digits, or '_'",
            json,
        ));
    }
    if value.contains('\0') {
        return Err(ParseError::new(
            "invalid_arguments",
            "--env value must not contain NUL bytes",
            json,
        ));
    }
    Ok((key.to_owned(), value.to_owned()))
}

fn repl_usage_error(message: impl Into<String>, json: bool) -> ParseError {
    ParseError::with_exit_code(
        "invalid_arguments",
        message,
        json,
        super::domains::repl_cmd::EXIT_REPL_USAGE_OR_HOST,
    )
}

fn validate_repl_id(flag: &str, raw: &str, json: bool) -> Result<String, ParseError> {
    let valid = !raw.is_empty()
        && raw.len() <= 128
        && !raw.contains("..")
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
    if !valid {
        return Err(repl_usage_error(
            format!("{flag} must contain 1..=128 ASCII letters, digits, '-', '_', '.', or ':'"),
            json,
        ));
    }
    Ok(raw.to_owned())
}

fn parse_repl_timeout_ms(raw: &str, json: bool) -> Result<u32, ParseError> {
    let min = super::domains::repl_cmd::MIN_REPL_TIMEOUT_MS;
    let max = super::domains::repl_cmd::MAX_REPL_TIMEOUT_MS;
    let ms = raw.parse::<u32>().map_err(|_| {
        repl_usage_error(
            format!("--timeout must be an integer between {min} and {max} ms"),
            json,
        )
    })?;
    if !(min..=max).contains(&ms) {
        return Err(repl_usage_error(
            format!("--timeout must be between {min} and {max} ms"),
            json,
        ));
    }
    Ok(ms)
}

fn parse_repl(
    args: &[String],
    after_dd: Option<&[String]>,
    json: bool,
) -> Result<CliCommand, ParseError> {
    if after_dd.is_none() && args.len() == 1 && args[0] == "guide" {
        return Ok(CliCommand::Repl(ReplCommand::Guide));
    }

    let mut source: Option<ReplSource> = None;
    let mut thread_id: Option<String> = None;
    let mut session_id: Option<String> = None;
    let mut timeout_ms: Option<u32> = None;
    let mut reset = false;
    let mut idx = 0;

    let set_source = |slot: &mut Option<ReplSource>, next: ReplSource| -> Result<(), ParseError> {
        if slot.is_some() {
            return Err(repl_usage_error(
                "pass only one code source: inline \"<code>\", --file <path>, or - (stdin)",
                json,
            ));
        }
        *slot = Some(next);
        Ok(())
    };

    while idx < args.len() {
        let arg = &args[idx];
        match arg.as_str() {
            "guide"
                if source.is_none()
                    && thread_id.is_none()
                    && session_id.is_none()
                    && timeout_ms.is_none()
                    && !reset
                    && after_dd.is_none() =>
            {
                return Err(repl_usage_error("usage: goat2 repl guide [--json]", json));
            }
            "-" => {
                set_source(&mut source, ReplSource::Stdin)?;
                idx += 1;
            }
            "--file" | "-f" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(repl_usage_error("--file requires a path", json));
                };
                if val.is_empty() || val.contains('\0') {
                    return Err(repl_usage_error(
                        "--file must be a non-empty path without NUL bytes",
                        json,
                    ));
                }
                set_source(&mut source, ReplSource::File(PathBuf::from(val)))?;
                idx += 1;
            }
            "--thread" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(repl_usage_error("--thread requires a thread id", json));
                };
                if thread_id.is_some() {
                    return Err(repl_usage_error(
                        "--thread may only be specified once",
                        json,
                    ));
                }
                thread_id = Some(validate_repl_id("--thread", val, json)?);
                idx += 1;
            }
            "--session" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(repl_usage_error("--session requires a session id", json));
                };
                if session_id.is_some() {
                    return Err(repl_usage_error(
                        "--session may only be specified once",
                        json,
                    ));
                }
                session_id = Some(validate_repl_id("--session", val, json)?);
                idx += 1;
            }
            "--timeout" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(repl_usage_error("--timeout requires milliseconds", json));
                };
                if timeout_ms.is_some() {
                    return Err(repl_usage_error(
                        "--timeout may only be specified once",
                        json,
                    ));
                }
                timeout_ms = Some(parse_repl_timeout_ms(val, json)?);
                idx += 1;
            }
            "--reset" => {
                reset = true;
                idx += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--file=") {
                    if val.is_empty() || val.contains('\0') {
                        return Err(repl_usage_error(
                            "--file must be a non-empty path without NUL bytes",
                            json,
                        ));
                    }
                    set_source(&mut source, ReplSource::File(PathBuf::from(val)))?;
                } else if let Some(val) = other.strip_prefix("--thread=") {
                    if thread_id.is_some() {
                        return Err(repl_usage_error(
                            "--thread may only be specified once",
                            json,
                        ));
                    }
                    thread_id = Some(validate_repl_id("--thread", val, json)?);
                } else if let Some(val) = other.strip_prefix("--session=") {
                    if session_id.is_some() {
                        return Err(repl_usage_error(
                            "--session may only be specified once",
                            json,
                        ));
                    }
                    session_id = Some(validate_repl_id("--session", val, json)?);
                } else if let Some(val) = other.strip_prefix("--timeout=") {
                    if timeout_ms.is_some() {
                        return Err(repl_usage_error(
                            "--timeout may only be specified once",
                            json,
                        ));
                    }
                    timeout_ms = Some(parse_repl_timeout_ms(val, json)?);
                } else if other.starts_with('-') {
                    return Err(repl_usage_error(
                        format!("unknown option for repl: {}", flag_name_only(other)),
                        json,
                    ));
                } else {
                    set_source(&mut source, ReplSource::Inline(other.to_owned()))?;
                }
                idx += 1;
            }
        }
    }

    if let Some(trailing) = after_dd {
        if trailing.len() > 1 {
            return Err(repl_usage_error(
                "pass a single inline code argument after `--`",
                json,
            ));
        }
        if let Some(code) = trailing.first() {
            if code == "-" {
                set_source(&mut source, ReplSource::Stdin)?;
            } else {
                set_source(&mut source, ReplSource::Inline(code.clone()))?;
            }
        }
    }

    if thread_id.is_some() && session_id.is_some() {
        return Err(repl_usage_error(
            "pass either --thread or --session, not both",
            json,
        ));
    }
    if thread_id
        .as_deref()
        .is_some_and(|tid| tid.starts_with("repl-session:"))
    {
        return Err(repl_usage_error(
            "--thread cannot use the reserved 'repl-session:' namespace prefix",
            json,
        ));
    }

    let Some(source) = source else {
        return Err(repl_usage_error(
            "usage: goat2 repl (\"<code>\" | --file <path> | - | guide) [--thread <id> | --session <id>] [--timeout <ms>] [--reset] [--json]",
            json,
        ));
    };

    Ok(CliCommand::Repl(ReplCommand::Run {
        source,
        thread_id,
        session_id,
        timeout_ms,
        reset,
    }))
}
