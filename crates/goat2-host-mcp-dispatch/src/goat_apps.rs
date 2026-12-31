//! GOAT apps on this host: which parts of it they use, who may call and manage them, and how a webhook wakes a bot or a
//! thread. What apps are and do is in [goat2_host_ports::apps].

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::goat_app::{GoatAppCaller, GoatAppWebhookTarget};
use goat2_contracts::{InputMode, ThreadId};
use goat2_host_core::core::Host;
use goat2_host_mcp::goat_app_servers::GoatAppServers;
use goat2_host_mcp::goat_app_sidecars::GoatAppSidecars;
use goat2_host_ports::apps::secrets::AppVault;
use goat2_host_ports::apps::source::GitHub;
use goat2_host_ports::apps::webhooks::AppWaker;
use goat2_host_ports::apps::{AppParts, AppsHub, ONE_MORE_MESSAGE, caller_of};
use goat2_host_ports::mcp::goat_apps::{LIST, MANAGE, ManageArgs, gate_target};
use serde_json::Value;
use tokio::sync::{OwnedMutexGuard, oneshot};

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult, WsHost as _};
use crate::bot::capabilities::{authorize_local_owner, lineage_owned};
use crate::core::actor::{InputAck, Msg, NewInput, OwningBotResolution, resolve_owning_bot_status};
use crate::core::commands::{ask_answered, is_bot_work_caller};
use crate::cua::desk::is_inside_run;

/// The parts of `host` that its apps use.
pub fn parts(host: &Host) -> AppParts {
    AppParts {
        render: host.artifact_render(),
        sidecars: Arc::new(GoatAppSidecars::default()),
        servers: Arc::new(GoatAppServers::default()),
        source: Arc::new(GitHub(host.forge())),
        vault: AppVault::new(&host.options().data_dir, host.settings_store().clone()),
        waker: Arc::new(Waker(host.clone())),
    }
}

/// The hub of the apps of `host`. None when their store does not open.
pub fn start(host: &Host) -> Option<Arc<AppsHub>> {
    AppsHub::start(&host.options().data_dir, parts(host))
}

fn answer(done: Result<Value, Box<SurfaceError>>) -> SurfaceResult {
    done.map_or_else(|e| (*e).into(), SurfaceResult::ok)
}

fn refusal(code: ErrorCode, reason: &str, message: &str) -> Box<SurfaceError> {
    Box::new(SurfaceError::new(code, reason, message, false))
}

fn hub(host: &Host) -> Result<Arc<AppsHub>, Box<SurfaceError>> {
    let message = "GOAT apps are not running on this host.";
    let gone = || refusal(ErrorCode::Unavailable, "not_supported", message);
    AppsHub::of(&host.options().data_dir).ok_or_else(gone)
}

/// Only a conversation that this machine's owner, or a bot of theirs, has here. The first check is the one of every tool
/// that manages this machine. The second also leaves out what somebody outside asked for ([who]).
async fn owner_only(host: &Host, caller: &Caller) -> Result<(), Box<SurfaceError>> {
    const ACTION: &str = "Managing GOAT apps";
    authorize_local_owner(host, caller, ACTION)?;
    if let GoatAppCaller::LocalAgent | GoatAppCaller::Bot = who(host, caller).await {
        return Ok(());
    }
    let why = format!(
        "{ACTION} needs a run that this machine's owner asked for, and this one does not show that. {ONE_MORE_MESSAGE}"
    );
    Err(refusal(ErrorCode::PermissionDenied, "not_allowed", &why))
}

fn decode(args: Value) -> Result<ManageArgs, Box<SurfaceError>> {
    serde_json::from_value(args).map_err(|e| {
        let (code, why) = (ErrorCode::InvalidRequest, e.to_string());
        refusal(code, "invalid_request", &why)
    })
}

/// Asks the control gate for one change. In full access it passes at once when a person stands behind the run. In every
/// other run and mode the person is asked: a run that a webhook started carries the text of a stranger. The run cannot end
/// while the answer is held.
async fn ask(
    host: &Host,
    caller: &Caller,
    call: &ManageArgs,
    change: Option<&str>,
) -> Result<Option<OwnedMutexGuard<()>>, SurfaceResult> {
    let Some(change) = change else {
        return Ok(None);
    };
    let target = gate_target(call, change);
    let gate = crate::control::gate::fence_and_authorize_write;
    gate(host, caller, MANAGE, Some(&target)).await.map(Some)
}

/// The check of [MANAGE] before the key of the call is taken, so that the same call can come again once the person
/// answered. A change that cannot be described is left to [dispatch]: a repeated removal gets its first answer, although
/// the app is gone.
pub(crate) async fn authorize(
    host: &Host,
    caller: &Caller,
    args: &Value,
) -> Result<(), SurfaceResult> {
    let refused = |e: Box<SurfaceError>| SurfaceResult::from(*e);
    owner_only(host, caller).await.map_err(refused)?;
    let mut call = decode(args.clone()).map_err(refused)?;
    let apps = hub(host).map_err(refused)?;
    match apps.describe(&mut call).await {
        Ok(change) => ask(host, caller, &call, change.as_deref()).await.map(drop),
        Err(_) => Ok(()),
    }
}

pub(crate) async fn dispatch(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> SurfaceResult {
    let done = match path {
        LIST | MANAGE => for_owner(host, caller, path, args).await,
        _ => match hub(host) {
            Ok(apps) => {
                let who = who(host, caller).await;
                Ok(answer(apps.dispatch(who, path, args).await))
            }
            Err(gone) => Err((*gone).into()),
        },
    };
    done.unwrap_or_else(|refused| refused)
}

async fn for_owner(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Result<SurfaceResult, SurfaceResult> {
    let refused = |e: Box<SurfaceError>| SurfaceResult::from(*e);
    owner_only(host, caller).await.map_err(refused)?;
    let apps = hub(host).map_err(refused)?;
    if path == LIST {
        return Ok(answer(apps.list(args).await));
    }
    let mut call = decode(args).map_err(refused)?;
    let change = apps.describe(&mut call).await;
    let change = change.map_err(refused)?;
    let run = ask(host, caller, &call, change.as_deref()).await?;
    // Everything else of the run would wait for a download.
    let _run = run.filter(|_| !matches!(call.action.as_str(), "install_github" | "update_sha"));
    Ok(answer(apps.manage(call, change).await))
}

/// Who a call is for. A thread that others than the owner reach counts as from outside, also when it is a bot's: a guest
/// of a channel talks there. So does a run of the owner's own thread that such a guest or an outside client has a part
/// in, directly or through other threads. When the owner speaks there again, that run is the owner's.
async fn who(host: &Host, caller: &Caller) -> GoatAppCaller {
    let (thread, run) = (&caller.thread_id, &caller.run_id);
    if !lineage_owned(host, thread) || !is_inside_run(host, thread, run).await {
        return GoatAppCaller::ExternalAcp;
    }
    caller_of(
        caller,
        |thread| host.store().card(thread),
        |card| {
            is_bot_work_caller(host, card)
                || !matches!(
                    resolve_owning_bot_status(host, card),
                    OwningBotResolution::NotABot
                )
        },
    )
}

struct Waker(Host);

impl Waker {
    fn thread(&self, target: &GoatAppWebhookTarget) -> Option<ThreadId> {
        let thread = match target {
            GoatAppWebhookTarget::Bot { bot_id } => {
                let bot = self.0.bot(bot_id);
                bot.filter(|bot| bot.archived_at.is_none())?
                    .session_thread_id
            }
            GoatAppWebhookTarget::Thread { thread_id } => thread_id.clone(),
        };
        let card = self.0.store().card(&thread)?;
        card.archived_at.is_none().then_some(thread)
    }
}

#[async_trait]
impl AppWaker for Waker {
    fn knows(&self, target: &GoatAppWebhookTarget) -> bool {
        self.thread(target).is_some()
    }

    /// Queued as a run of its own, never steered into one a person started. No rule takes the prefix of `key` for a
    /// person's or for GOAT's own wake.
    async fn wake(
        &self,
        target: &GoatAppWebhookTarget,
        text: String,
        key: String,
    ) -> Result<(), String> {
        let host = self.0.clone();
        let thread = self.thread(target).ok_or("the bot or thread is gone")?;
        crate::bot::output_allowed(&host, &thread).await?;
        let input = NewInput {
            mode: Some(InputMode::Followup),
            ..NewInput::system(text, key)
        };
        let (took, taken) = oneshot::channel();
        // On a bot's thread the rest of the answer comes only after the turn.
        let asked = tokio::spawn(async move {
            let took = |_: &InputAck| {
                let _ = took.send(());
            };
            ask_answered(&host, &thread, |tx| Msg::Input(input, tx), took).await
        });
        if taken.await.is_ok() {
            return Ok(());
        }
        match asked.await {
            Ok(answer) => answer.map(drop).map_err(|refused| refused.message),
            Err(_) => Err("the wake stopped".into()),
        }
    }
}
