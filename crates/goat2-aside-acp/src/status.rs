//! What GOAT may ask the Aside CLI by itself, and which account a local turn uses.
//!
//! With the app closed, most commands of the CLI open it, so they run only while it is open. An old CLI
//! can read `usage`, which it does not know, as a task. It knows the other commands.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde_json::Value;
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::cli;
use crate::cli_discovery::DiscoveredAccount;
use crate::config::AsideAcpConfig;
use crate::errors::AsideError;
use crate::server::ServerContext;
use crate::usage::AsideUsageSummary;

const VERSION_TIMEOUT_SECS: u64 = 5;
/// Windows needs two seconds to report a closed loopback port.
const APP_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_HEALTH_BYTES: usize = 64 * 1024;
/// All questions of one check. The billing reply alone can take 15 s, and the host's status check
/// (goat2-engine-acp probe_aside.rs) waits longer than this and the Remote Control probe together.
const CHECK_TIMEOUT: Duration = Duration::from_secs(19);
/// Longest wait of [can_stop]. The bridge answers nobody before it, and the host's check waits 38 s.
const STOP_CHECK_TIMEOUT: Duration = Duration::from_secs(8);

/// The turn ends after this question, which took about 0.1 s where it was measured.
const CONTEXT_TIMEOUT: Duration = Duration::from_secs(1);
/// After a question that took too long, the next turns end without it.
const CONTEXT_PAUSE: Duration = Duration::from_secs(5 * 60);

#[derive(Clone)]
pub(crate) struct Cli {
    pub(crate) version: String,
    /// It has `aside usage`, the newest command GOAT needs.
    current: bool,
}

type SeenFile = (PathBuf, Option<SystemTime>, u64);

/// What the CLI is, asked once per file. These two questions never start a task, whatever its age.
pub(crate) async fn cli(cfg: &AsideAcpConfig) -> Result<Cli, AsideError> {
    static SEEN: Mutex<Option<HashMap<SeenFile, Cli>>> = Mutex::const_new(None);
    let file = std::fs::metadata(&cfg.aside_bin)
        .ok()
        .map(|meta| (cfg.aside_bin.clone(), meta.modified().ok(), meta.len()));
    let mut seen = SEEN.lock().await;
    if let Some(file) = &file
        && let Some(cli) = seen.as_ref().and_then(|seen| seen.get(file))
    {
        return Ok(cli.clone());
    }
    let ask = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    let version = cli::run_query(cfg, &ask(&["--version"]), VERSION_TIMEOUT_SECS).await?;
    let version = version.trim().to_owned();
    if !version.starts_with(|c: char| c.is_ascii_digit()) || version.contains(char::is_whitespace) {
        return Err(AsideError::internal(
            "The Aside CLI did not say its version, so GOAT asked it nothing else.",
        ));
    }
    // A CLI without the command prints its general help.
    let help = cli::run_query(cfg, &ask(&["usage", "--help"]), VERSION_TIMEOUT_SECS).await?;
    let current = help.trim_start().starts_with("Usage: aside usage");
    let cli = Cli { version, current };
    if let Some(file) = file {
        seen.get_or_insert_default().insert(file, cli.clone());
    }
    Ok(cli)
}

pub(crate) async fn current_cli(cfg: &AsideAcpConfig) -> Result<(), AsideError> {
    let Cli { version, current } = cli(cfg).await?;
    if current {
        return Ok(());
    }
    Err(AsideError::CliOutdated {
        message: format!(
            "Aside CLI {version} is too old for GOAT. Update the CLI in Aside under Settings > Developers, then check again."
        ),
    })
}

/// Whether the Aside app runs here, from the loopback address the CLI itself asks. Opens nothing.
/// Fine too where there is no Aside app (Linux), since no command can open one.
pub(crate) async fn app_open(cfg: &AsideAcpConfig) -> Result<(), AsideError> {
    let Some(app) = &cfg.local_app else {
        return Ok(());
    };
    let unknown = || AsideError::internal("GOAT could not tell whether Aside is running.");
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(APP_TIMEOUT)
        .build()
        .map_err(|_| unknown())?;
    let mut reply = match client.get(format!("{app}/health")).send().await {
        Ok(reply) => reply,
        Err(error) if error.is_connect() && !error.is_timeout() => {
            return Err(AsideError::BrowserClosed {
                message: "Aside is not running.".to_owned(),
            });
        }
        Err(_) => return Err(unknown()),
    };
    let mut body = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(|_| unknown())? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_HEALTH_BYTES {
            return Err(unknown());
        }
    }
    // Any program can listen there.
    let health: Value = serde_json::from_slice(&body).map_err(|_| unknown())?;
    if health.get("service").and_then(Value::as_str) != Some("aside-daemon") {
        return Err(unknown());
    }
    match health.get("ready").and_then(Value::as_bool) {
        Some(true) => Ok(()),
        Some(false) => Err(AsideError::internal("Aside is still starting.")),
        None => Err(unknown()),
    }
}

/// Whether `session stop` runs without opening a closed app. For a remote host the CLI needs no app
/// after `aside login`, which an answer about usage proves.
pub(crate) async fn can_stop(cfg: &AsideAcpConfig) -> bool {
    let check = async {
        app_open(cfg).await.is_ok()
            || !cfg.on_this_machine()
                && current_cli(cfg).await.is_ok()
                && cli::probe_usage(cfg, None).await.is_ok()
    };
    let checked = tokio::time::timeout(STOP_CHECK_TIMEOUT, check).await;
    checked.unwrap_or(false)
}

/// The size of a session's context after a turn. Opens no closed app, and a slow answer is given up.
pub(crate) async fn context_usage(ctx: &ServerContext, session_id: &str) -> Option<Value> {
    let cfg = &ctx.config;
    let pause = || ctx.context_pause.lock().expect("context pause");
    if pause().is_some_and(|until| Instant::now() < until) {
        return None;
    }
    let ask = async {
        if !cfg.on_this_machine() {
            return None;
        }
        current_cli(cfg).await.ok()?;
        app_open(cfg).await.ok()?;
        cli::context_usage(cfg, session_id).await
    };
    let asked = tokio::time::timeout(CONTEXT_TIMEOUT, ask).await;
    *pause() = asked.is_err().then(|| Instant::now() + CONTEXT_PAUSE);
    asked.ok().flatten()
}

/// The account of local turns, when Aside named it, with its plan or why that is not known.
pub(crate) struct AccountCheck {
    pub(crate) account: Option<String>,
    pub(crate) usage: Result<AsideUsageSummary, AsideError>,
}

impl From<Result<AsideUsageSummary, AsideError>> for AccountCheck {
    fn from(usage: Result<AsideUsageSummary, AsideError>) -> Self {
        Self {
            account: None,
            usage,
        }
    }
}

pub(crate) async fn check_account(cfg: &AsideAcpConfig) -> AccountCheck {
    let check = async {
        if let Err(error) = current_cli(cfg).await {
            return Err(error).into();
        }
        // A token and a remote host do not use the app on this machine.
        if cfg.active_token().is_some() || !cfg.on_this_machine() || cfg.local_app.is_none() {
            return cli::probe_usage(cfg, cfg.account_selector()).await.into();
        }
        if let Err(error) = app_open(cfg).await {
            return Err(error).into();
        }
        check_local_account(cfg).await
    };
    let late = || AsideError::internal("The Aside CLI did not answer in time.");
    let checked = tokio::time::timeout(CHECK_TIMEOUT, check).await;
    checked.unwrap_or_else(|_| Err(late()).into())
}

/// Without `--account`, `aside usage` prefers the account of `aside login`, which local turns do not
/// use. With it, the CLI reads that account from the running app.
async fn check_local_account(cfg: &AsideAcpConfig) -> AccountCheck {
    let (account, known) = match cfg.account_selector() {
        Some(account) => (account.to_owned(), None),
        None => {
            let accounts = match cli::list_accounts(cfg).await {
                Ok(accounts) => accounts,
                Err(error) => return Err(error).into(),
            };
            let active = accounts.iter().find(|account| account.active);
            let Some(account) = active.map(|account| account.selector.clone()) else {
                return Err(AsideError::internal(
                    "Aside did not say which of its accounts it uses.",
                ))
                .into();
            };
            (account, Some(accounts))
        }
    };
    let usage = local_usage(cfg, &account, known).await;
    AccountCheck {
        account: Some(account),
        usage,
    }
}

async fn local_usage(
    cfg: &AsideAcpConfig,
    account: &str,
    known: Option<Vec<DiscoveredAccount>>,
) -> Result<AsideUsageSummary, AsideError> {
    let error = match cli::probe_usage(cfg, Some(account)).await {
        Err(error) => error,
        usage => return usage,
    };
    if error.to_string().contains("needs Aside Browser running") {
        return Err(AsideError::internal(
            "Aside is running, but its CLI could not reach it. Restart Aside, then check again.",
        ));
    }
    if !matches!(error, AsideError::SignedOut { .. }) {
        return Err(error);
    }
    let accounts = match known {
        Some(accounts) => accounts,
        None => cli::list_accounts(cfg).await.unwrap_or_default(),
    };
    Err(AsideError::AccountSignedOut {
        another: another_is_signed_in(&accounts, account),
    })
}

fn another_is_signed_in(accounts: &[DiscoveredAccount], used: &str) -> bool {
    // `u0:<profile>`, `u0` and `0` name the same account.
    let id = |selector: &str| {
        let account = selector.split(':').next().unwrap_or_default().trim();
        account.trim_start_matches(['u', 'U']).to_owned()
    };
    accounts
        .iter()
        .any(|account| account.has_session && id(&account.selector) != id(used))
}
