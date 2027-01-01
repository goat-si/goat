//! Whether Aside has GOAT's MCP server among its own. Aside takes no MCP servers for one session, so without
//! that entry its agent has no GOAT tools.

use std::time::{Duration, Instant};

use goat2_engine_api::aside_skills::selected_account_id;
use goat2_engine_api::spawn_guard::NoConsoleWindow as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use url::Url;

use crate::cli;
use crate::config::AsideAcpConfig;
use crate::errors::AsideError;
use crate::server::ServerContext;

const TIMEOUT: Duration = Duration::from_secs(2);
/// How long a look counts. A found problem counts until a thread was told, so one look too late is said in the next turn.
const FOUND_FOR: Duration = Duration::from_secs(600);

/// Compares the entries with GOAT's address and prints one state. Nothing of another server leaves Aside: its address
/// may hold a secret.
const FIND_ENTRY: &str = r"const goat = new URL('GOAT_ADDRESS');
const mcp = aside.settings.get('mcp') ?? {};
const states = Object.entries(mcp.servers ?? {}).map(([name, entry]) => {
  const { enabled, url } = entry ?? {};
  if (!URL.canParse(url)) return '';
  const to = new URL(url);
  const on = enabled !== false;
  const lists = [].concat(mcp.inventories?.[name]?.tools ?? []).some((tool) => (tool?.name ?? tool) === 'goat_call');
  const host = to.hostname.replace('localhost', '127.0.0.1');
  const here = to.protocol === goat.protocol && [goat.hostname, '[::1]'].includes(host);
  const exact = here && host === goat.hostname && to.pathname === goat.pathname;
  if (exact && to.port === goat.port) return on ? (lists ? 'connected' : 'no_tools') : 'off';
  if (!on || !here) return '';
  if (to.port === goat.port && to.pathname.replace(/[/]+$/, '') === goat.pathname) return 'wrong_address';
  return exact && lists ? 'other_goat' : '';
});
const order = ['connected', 'no_tools', 'off', 'wrong_address', 'other_goat'];
console.log(order.find((state) => states.includes(state)) ?? 'missing');";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GoatTools {
    Connected,
    Missing,
    Off,
    /// The entry is on, but Aside lists no GOAT tool for it.
    NoTools,
    /// There is no entry for this GOAT, but a working one for another GOAT on this computer.
    OtherGoat,
    /// The entry says [::1], where the host does not listen, or has a slash at the end, which it answers with 404.
    WrongAddress,
}

/// None when it is not known. Opens no closed app and gives up on a slow answer.
pub async fn check(cfg: &AsideAcpConfig) -> Option<GoatTools> {
    let ask = async {
        let goat = Url::parse(cfg.goat_mcp_url.as_deref()?).ok()?;
        if !cfg.on_this_machine() {
            return None;
        }
        crate::status::current_cli(cfg).await.ok()?;
        crate::status::app_open(cfg).await.ok()?;
        let goat = goat.as_str().replace('\'', "%27");
        let script = FIND_ENTRY.replace("GOAT_ADDRESS", &goat);
        let printed = cli::run_repl(cfg, &script).await.ok()?;
        serde_json::from_value(json!(printed.trim())).ok()
    };
    tokio::time::timeout(TIMEOUT, ask).await.ok().flatten()
}

/// An error when Aside is closed or GOAT cannot tell. None when the settings name an Aside of another machine.
pub async fn app_open(cfg: &AsideAcpConfig) -> Option<Result<(), AsideError>> {
    if !cfg.on_this_machine() {
        return None;
    }
    Some(crate::status::app_open(cfg).await)
}

/// One account of Aside on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The number the CLI gives it, such as u1. Its settings, and so its MCP servers, go by that number, whoever is signed in.
    pub id: String,
    /// What a person reads.
    pub name: Option<String>,
}

/// Whether the settings name the account by a word. The CLI takes only a number, such as 1 or u1, and refuses every command then.
pub fn has_wrong_account(cfg: &AsideAcpConfig) -> bool {
    (cfg.account_selector()).is_some_and(|name| selected_account_id(name).is_none())
}

/// The id of [account], without a question to the CLI when the settings name the number.
pub async fn account_id(cfg: &AsideAcpConfig) -> Option<String> {
    match cfg.account_selector().and_then(selected_account_id) {
        Some(number) => Some(format!("u{number}")),
        None => account(cfg).await.map(|account| account.id),
    }
}

/// The account whose settings [check] looks at. None beside an API token, which names its own account, and when the CLI does
/// not say it. Call it only while the app runs.
pub async fn account(cfg: &AsideAcpConfig) -> Option<Account> {
    if !cfg.on_this_machine() || cfg.active_token().is_some() || has_wrong_account(cfg) {
        return None;
    }
    let selected = cfg.account_selector().and_then(selected_account_id);
    let asked = tokio::time::timeout(TIMEOUT, cli::list_accounts(cfg)).await;
    let accounts = asked.ok().and_then(Result::ok).unwrap_or_default();
    let found = accounts.into_iter().find(|account| match selected {
        Some(id) => selected_account_id(&account.selector) == Some(id),
        None => account.active,
    });
    let id = selected.or_else(|| selected_account_id(&found.as_ref()?.selector))?;
    let id = format!("u{id}");
    let label = found.map(|account| account.label);
    let name = match label.filter(|label| *label != id) {
        Some(label) => format!("{label} ({id})"),
        None => id.clone(),
    };
    let name = Some(name);
    Some(Account { id, name })
}

/// Whether [show_app] can do anything here.
pub const CAN_SHOW_APP: bool = cfg!(target_os = "macos");

/// Brings the running Aside to the front. Ask [app_open] before, because this opens a closed one.
pub async fn show_app() -> bool {
    let mut open = tokio::process::Command::new("/usr/bin/open");
    open.args(["-a", "Aside"]).kill_on_drop(true);
    open.no_console_window();
    let Ok(mut child) = goat2_engine_api::spawn_guard::spawn_locked(|| open.spawn()) else {
        return false;
    };
    let ended = tokio::time::timeout(TIMEOUT, child.wait()).await;
    ended.is_ok_and(|status| status.is_ok_and(|status| status.success()))
}

/// What a thread that was not told yet has to hear about its agent's GOAT tools.
pub(crate) async fn look(ctx: &ServerContext, session_id: &str) -> Option<Value> {
    if (ctx.sessions.lock().await.get(session_id)).is_none_or(|live| live.told_goat_tools) {
        return None;
    }
    let kept = *ctx.goat_tools_found.lock().await;
    let state = match kept {
        Some((at, state)) if at.elapsed() < FOUND_FOR => state,
        _ => {
            let state = check(&ctx.config).await?;
            *ctx.goat_tools_found.lock().await = Some((Instant::now(), state));
            state
        }
    };
    let (title, description) = match state {
        GoatTools::Connected => return None,
        GoatTools::Missing => (
            "Aside has no entry for this GOAT, so this agent cannot use its tools. Settings > Providers > Aside says how to add it.",
            "The tools are there from the first message after that.",
        ),
        GoatTools::Off => (
            "GOAT tools are switched off in Aside. Switch them on in the MCP settings of Aside.",
            "The tools are there from the first message after that.",
        ),
        GoatTools::OtherGoat => (
            "The GOAT tools of this Aside agent belong to another GOAT on this computer. Settings > Providers > Aside says how to add this one.",
            "Aside has an entry for a GOAT with another address, such as Stable beside Nightly. Those tools do not act in this thread.",
        ),
        GoatTools::WrongAddress => (
            "GOAT's entry in Aside has an address that cannot work. Settings > Providers > Aside says the right one.",
            "GOAT answers at 127.0.0.1 and without a slash at the end.",
        ),
        GoatTools::NoTools => (
            "Aside lists no tools for this GOAT. Check GOAT's entry in the MCP settings of Aside.",
            "Its key may be wrong or expired.",
        ),
    };
    Some(json!({
        "sessionUpdate": "notice",
        "severity": "warning",
        "title": title,
        "description": description
    }))
}

/// Says it, once in a thread. A notice ends the answer before it, so call this only before the first text or tool of a
/// turn.
pub(crate) async fn tell(ctx: &ServerContext, session_id: &str, notice: &Mutex<Option<Value>>) {
    let Some(notice) = notice.lock().await.take() else {
        return;
    };
    if let Some(live) = ctx.sessions.lock().await.get_mut(session_id) {
        live.told_goat_tools = true;
    }
    // The person may add the entry now.
    *ctx.goat_tools_found.lock().await = None;
    // A turn that fails saves nothing else.
    let _ = ctx.persist_session(session_id).await;
    ctx.send_session_update(session_id, notice);
}
