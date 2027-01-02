//! Manual argument parser for the `goat2` CLI (matching `config.rs` style).

use std::path::PathBuf;

use goat2_contracts::{AccountProvider, MachineInterest, ProviderCodeMode, UsageLedgerWindow};

use crate::auth::client_tokens::{
    AUTH_STANDARD_CLIENT_SCOPES, ClientTokenMode, SCOPE_ORCHESTRATION_APPROVE, redact_client_tokens,
};
use crate::connect::{
    ConnectCommand, ConnectPhoneCommand, DEFAULT_INVITE_TTL_SECS, MAX_INVITE_TTL_SECS,
    MIN_INVITE_TTL_SECS, normalize_verify_code, validate_join_token, validate_login_url,
    validate_phone_request_id, validate_target_id,
};

use super::service_cmd::{ServicePlatform, validate_label};

mod access;
mod accounts;
mod board;
mod cloud;
mod connect;
mod domains;
mod history;
mod host;
mod offline;
mod provider;
mod pull_request;
mod repl;
mod service;
mod slot;
mod storage;
mod thread;
mod uninstall;

use access::*;
use accounts::parse_provider_accounts;
pub use accounts::{PolicyChange, ProviderCommand, SignInHandoff, provider_help};
pub use board::BoardCommand;
use board::*;
pub use cloud::CloudCommand;
use cloud::*;
use connect::*;
use domains::*;
use history::*;
use host::*;
pub use offline::{ReceiptCommand, SchemaArgs, SchemaFormat};
use offline::{parse_receipt, parse_schema};
use provider::*;
pub use pull_request::PrCommand;
use pull_request::parse_pr;
use repl::*;
use service::*;
use slot::*;
pub use storage::StorageCommand;
use storage::*;
use thread::*;
pub use thread::{ThreadDeleteFinishedArgs, ThreadWaitArgs};
pub use uninstall::UninstallArgs;
use uninstall::*;
/// Top-level usage text printed for `-h` / `--help`.
pub const HELP_TEXT: &str = "\
Usage: goat2 [GLOBAL OPTIONS] <COMMAND>

Global options (may appear anywhere):
  --json                 Emit compact JSON output
  --data-dir <path>      Override the GOAT 2 data directory (default: GOAT2_DATA_DIR, GOAT2_HOME or ~/.goat2)
  -h, --help             Show this help message
  -V, --version          Show version information

Commands:
  connect [status]
  connect invite [--ttl <seconds>] [--phone [--wait]]
  connect phone [list]
  connect phone pending
  connect phone approve <request_id> [--verify-code <6-digit>]
  connect phone deny <request_id>
  connect join <token_or_code> [--name <name>]
  connect join-qr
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
  provider list [--all-hosts] [--host <host>]
  provider add <driver> [--alias <name>] [--login] [--host <host>]
  provider login [<id|driver:alias>] [--resume <flow_id>] [--handoff browser|aside] [--host <host>]
  provider logout <id|driver:alias> [--host <host>]
  provider use <driver> <id|alias> [--move-threads] [--host <host>]
  provider pause <id|driver:alias> --on|--off [--host <host>]
  provider rename <id|driver:alias> <new-name> [--host <host>]
  provider order <driver> <id1,id2,...> [--host <host>]
  provider remove <id|driver:alias> [--yes] [--host <host>]
  provider policy [--auto-switch on|off] [--exclude-api-keys on|off] [--codex-credits on|off] [--passive-only on|off] [--session-switch ask|restart|keep] [--host <host>]    (goat2 provider policy --help says what each does)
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
  computer-use snapshot --pid <pid> --window-id <id> [--app <bundle_id_or_path>] [--since <snapshot_id>] [--compact] [--read-only]
  usage [--window today|7d|30d|all] [--refresh]
  usage receipt [--window today|7d|30d|90d|all]    (works without a running host; save the --json output to keep one)
  usage receipt --verify <file>
  stats [--days <n>] [--no-cache] [--telemetry-db <path>] [--session <id>] [--turns <n>]    (local activity heatmap, ISO-Monday streaks, peak-hour rhythm, Hamilton shares and per-turn promptTokens)
  schema [--list] [<name>...] [--format json|typescript]    (GOAT's contract types; works without a running host)
  pr files <url|owner/repo#number> [--cursor <cursor>] [--patch <path>]...
  pr artifacts <url|owner/repo#number> [--id <artifact_id> [--entry <path>]]
  service install [--dry-run] [--platform launchd|systemd] [--host-bin <path>] [--label <label>]
  service uninstall [--dry-run] [--platform launchd|systemd] [--label <label>]
  service status [--platform launchd|systemd] [--label <label>]
  uninstall [--dry-run | --yes] [--purge-data]    (shows what goes first; keeps your data folder unless --purge-data)
  host restart [--force]    (stops this machine's host and waits for the next one; refuses while threads work, --force interrupts them)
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
  secret discover --provider <id> [--vault <name>]    (1Password items as references; reads no secret)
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
  cloud capabilities
  cloud preflight --provider <id> --repo <url> [--branch <name>]... [--account <id>] [--refresh] [--alternatives]
  cloud start --provider <id> (--prompt <text> | --prompt-file <path>) [--repo <url> [--branch <name>]]... [--account <id>] [--title <text>] [--model <id>] [--effort <level>] [--vm <id>] [--os <name>] [--max-cost-cents <n>] [--request-id <id>]
  cloud list [--limit <n>] [--cursor <cursor>]
  cloud status [<session_id> [--refresh]]
  cloud sleep|stop <session_id> [--request-id <id>]
  cloud wake <session_id> --allow-wake [--request-id <id>]
  cloud keep-awake <session_id> [--off] [--request-id <id>]
  cloud raise-budget <session_id> --max-cost-cents <n> --allow-wake [--request-id <id>]
  doctor    (checks GOAT, its databases, the provider CLIs and this machine, and says how to fix what is wrong; exit 1 when something failed)
  doctor prompt-audit [--cwd <path>] [--dry-run | --apply [--plan-hash <hash>]]    (what an agent session reads before its first message, stale-line audit, and safe cleanup)
  doctor hook-footprint [--cwd <path>]    (the hooks your agent CLIs run, and what they add to a start; runs none of them)
  doctor --reindex-threads    (GOAT 2 must not be running on the data folder)
  doctor --storage [--dry-run] [--days <n>]
  storage audit [--days <n>] [--cache-dir <path>]
  storage breakdown [--cache-dir <path>]
  storage reclaim [--days <n>] [--cache-dir <path>] [--dry-run | --yes]
  storage reclaim --build-outputs [--dry-run | --yes]
  import goat1 [--from <dir>] [--dry-run]
  repl \"<code>\" [--thread <id> | --session <id>] [--timeout <ms>] [--reset]
  repl --file <path> [--thread <id> | --session <id>] [--timeout <ms>] [--reset]
  repl - [--thread <id> | --session <id>] [--timeout <ms>] [--reset]
  repl guide
  dispatch <message> [--title <text>] [--cwd <dir>] [--host <machine>] [--agent <name>] [--session <id>] [--key <id>]    (starts a thread as the client whose token is in GOAT_CLIENT_TOKEN)
  wait <thread_id> [--timeout <secs>] [--after-seq <n>] [--stream]
  thread wait <thread_id> [--timeout <secs>] [--after-seq <n>] [--stream]
  thread delete-finished <thread_id> [--include-unsaved] [--yes]    (lists the finished threads below it, deletes them with --yes)
  thread teleport <thread_id> (--to <node_id> [--source <node_id>] [--continue-with <note>] [--grace-secs <secs>] [--confirm] | --resume [--grace-secs <secs>] | --status | --reconcile-confirmed <dest_id> | --reconcile-absent <note> | --reopen <note>)    (--grace-secs sets the per-phase CLI poll window; host stop timeout is 60s)
  thread move <thread_id> (--project <project_id> | --clear-project) [--machine <node_id>]
  board status <board_id> [--machine <node_id_or_name>]
  board watch <board_id> [--machine <node_id_or_name>] [--after-seq <n>] [--timeout <secs>]
  board wake <board_id> [--member <id_or_alias>] [--urgent] [--machine <node_id_or_name>]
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
    /// The items of a 1Password account as references.
    Discover {
        provider: String,
        vault: Option<String>,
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

/// Subcommands for `goat2 doctor`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoctorCommand {
    /// Look at everything and change nothing.
    Check,
    /// `goat2 doctor prompt-audit` and `goat2 doctor hook-footprint`, for sessions in `cwd` (None: this folder).
    Audit {
        audit: DoctorAudit,
        cwd: Option<PathBuf>,
    },
    /// `goat2 doctor prompt-audit` with explicit cleanup preview (`--dry-run` / `--prune-stale`) or apply (`--apply`).
    PromptAudit {
        cwd: Option<PathBuf>,
        mode: PromptAuditMode,
    },
    /// Rebuild `cards.sqlite` from the thread folders (#5518).
    ReindexThreads,
    /// Move threads idle for `days` days (default 7) into cold storage: through the running host
    /// (`compact_storage`) or, when none runs on the data folder, on the store directly.
    Storage { dry_run: bool, days: Option<u32> },
}

/// Cleanup mode for `goat2 doctor prompt-audit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptAuditMode {
    DryRun,
    Apply { plan_hash: Option<String> },
}

/// What an agent session costs before its first message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoctorAudit {
    /// The prompt: GOAT's own, instruction files and skills.
    Prompt,
    /// The hooks of the agent CLIs.
    Hooks,
}

/// Subcommands for `goat2 import` (alias `goat2 migrate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportCommand {
    /// GOAT 1 thread history from a GOAT 1 `userdata` folder (#5518).
    Goat1 {
        from: Option<PathBuf>,
        dry_run: bool,
    },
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
    /// `goat2 provider` commands about accounts.
    Provider(ProviderCommand),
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
    /// `goat2 machines voters status|set|demote|promote` (#6394).
    MachinesVoters(crate::cli::domains::voters_cmd::VotersCli),
    ComputerUse {
        enabled: bool,
    },
    /// `goat2 computer-use install-driver`: install the pinned, verified driver locally.
    ComputerUseInstallDriver,
    /// `goat2 computer-use snapshot`: capture a read-only accessibility snapshot (with optional
    /// `--since` delta, `--compact` tree mode, and `--read-only` MCP enforcement).
    ComputerUseSnapshot {
        pid: u64,
        window_id: u64,
        app: Option<String>,
        since: Option<String>,
        compact: bool,
        read_only: bool,
    },
    Usage {
        window: UsageLedgerWindow,
        refresh: bool,
    },
    UsageReceipt(ReceiptCommand),
    Stats(crate::cli::domains::stats_cmd::StatsCli),
    Schema(SchemaArgs),
    Pr(PrCommand),
    /// `goat2 host restart` (#7237).
    HostRestart {
        force: bool,
    },
    ServiceInstall {
        dry_run: bool,
        platform: Option<ServicePlatform>,
        host_bin: Option<PathBuf>,
        label: Option<String>,
    },
    /// `goat2 uninstall`.
    Uninstall(UninstallArgs),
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
    /// `goat2 cloud`: agents on a provider's machines.
    Cloud(CloudCommand),
    Auth(AuthCommand),
    Repl(ReplCommand),
    ThreadWait(ThreadWaitArgs),
    /// `goat2 dispatch`: a thread started by a client outside GOAT.
    Dispatch(crate::cli::domains::dispatch_cmd::DispatchCli),
    ThreadDeleteFinished(ThreadDeleteFinishedArgs),
    ThreadTeleport(crate::cli::domains::teleport_cmd::ThreadTeleportArgs),
    ThreadMove(crate::cli::domains::teleport_cmd::ThreadMoveArgs),
    Board(BoardCommand),
    Doctor(DoctorCommand),
    Storage(StorageCommand),
    Import(ImportCommand),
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

    if help
        && let Some((head, tail)) = rest.split_first()
        && matches!(head.as_str(), "provider" | "providers")
    {
        return Ok(ParsedCli {
            json,
            data_dir,
            command: CliCommand::Provider(ProviderCommand::Help {
                topic: tail.first().cloned(),
            }),
        });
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
        "stats" => Ok(CliCommand::Stats(crate::cli::domains::stats_cmd::parse(
            tail, json,
        )?)),
        "schema" => parse_schema(tail, json),
        "pr" => parse_pr(tail, json),
        "service" => parse_service(tail, json),
        "uninstall" => parse_uninstall(tail, json),
        "host" => parse_host(tail, json),
        "update" => parse_update(tail, json),
        "slot" => parse_slot(tail, None, json),
        "mcp" => parse_mcp(tail, json),
        "bot" | "bots" => parse_bot(tail, json),
        "secret" | "secrets" => parse_secret(tail, json),
        "schedule" | "schedules" => parse_schedule(tail, json),
        "ssh" => parse_ssh(tail, json),
        "channel" | "channels" => parse_channel(tail, json),
        "dispatch" => Ok(CliCommand::Dispatch(
            crate::cli::domains::dispatch_cmd::parse(tail, json)?,
        )),
        "wait" => parse_wait(tail, json),
        "thread" | "threads" => parse_thread(tail, json),
        "board" | "boards" => parse_board(tail, json),
        "doctor" => parse_doctor(tail, json),
        "storage" => parse_storage(tail, json),
        "cloud" => parse_cloud(tail, json),
        "import" | "migrate" => parse_import(tail, json),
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
