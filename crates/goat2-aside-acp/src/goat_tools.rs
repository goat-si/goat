//! Whether Aside has GOAT's MCP server among its own. Aside takes no MCP servers for one session, so without
//! that entry its agent has no GOAT tools.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use url::Url;

use crate::cli;
use crate::config::AsideAcpConfig;
use crate::server::ServerContext;

const TIMEOUT: Duration = Duration::from_secs(2);
/// How long a found entry counts without another look.
const FOUND_FOR: Duration = Duration::from_secs(600);

/// Compares the entries with GOAT's address and prints one state. Nothing of another server leaves Aside: its address
/// may hold a secret.
const FIND_ENTRY: &str = r"const goat = new URL('GOAT_ADDRESS');
const mcp = aside.settings.get('mcp') ?? {};
const states = Object.entries(mcp.servers ?? {}).map(([name, { enabled, url }]) => {
  if (!URL.canParse(url)) return '';
  const to = new URL(url);
  const on = enabled !== false;
  const lists = (mcp.inventories?.[name]?.tools ?? []).some((tool) => (tool.name ?? tool) === 'goat_call');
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

/// What a thread that was not told yet has to hear about its agent's GOAT tools.
pub(crate) async fn look(ctx: &ServerContext, session_id: &str) -> Option<Value> {
    let found = |at: Instant| at.elapsed() < FOUND_FOR;
    if ctx.goat_tools_found.lock().await.is_some_and(found)
        || (ctx.sessions.lock().await.get(session_id)).is_none_or(|live| live.told_goat_tools)
    {
        return None;
    }
    let (title, description) = match check(&ctx.config).await? {
        GoatTools::Connected => {
            *ctx.goat_tools_found.lock().await = Some(Instant::now());
            return None;
        }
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
    // A turn that fails saves nothing else.
    let _ = ctx.persist_session(session_id).await;
    ctx.send_session_update(session_id, notice);
}
