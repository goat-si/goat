//! GOAT apps on this host: which parts of it they use, who may call and manage them, and how a webhook wakes a bot or a
//! thread. What apps are and do is in [goat2_host_ports::apps].

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::bot::{BotSessionCapabilities, BotTrustOrigin};
use goat2_contracts::goat_app::{GoatAppCaller, GoatAppWebhookTarget};
use goat2_contracts::{
    InputMode, InputSource, LogEvent, RuntimeMode, ThreadCard, ThreadId, ThreadKind,
    is_external_channel_thread_id,
};
use goat2_host_core::core::Host;
use goat2_host_mcp::goat_app_servers::GoatAppServers;
use goat2_host_mcp::goat_app_sidecars::GoatAppSidecars;
use goat2_host_ports::apps::secrets::{AppVault, slug_in};
use goat2_host_ports::apps::source::GitHub;
use goat2_host_ports::apps::webhooks::AppWaker;
use goat2_host_ports::apps::{AppParts, AppUser, AppsHub, ONE_MORE_MESSAGE, caller_of};
use goat2_host_ports::core::cross_thread::is_person_authored_input;
use goat2_host_ports::mcp::goat_apps::{LIST, MANAGE, ManageArgs, gate_target};
use goat2_host_ports::scheduled_tasks::is_scheduled_firing_id;
use serde_json::Value;
use tokio::sync::{OwnedMutexGuard, oneshot};

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult, WsHost as _};
use crate::app_page_control;
use crate::auth::{active_outside_client, active_remote_mcp};
use crate::bot::capabilities::{
    authorize_local_owner, effective_bot_capabilities, effective_thread_capabilities,
    is_external_boundary, lineage_owned, remote_launch_personal_capabilities,
};
use crate::core::actor::{InputAck, Msg, NewInput, OwningBotResolution, resolve_owning_bot_status};
use crate::core::commands::{ask_answered, is_bot_work_caller};
use crate::cua::desk::is_inside_run;

/// The first lines of a thread, in which its first message has to be.
const BEGINNING: usize = 64;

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

pub(crate) fn hub(host: &Host) -> Result<Arc<AppsHub>, Box<SurfaceError>> {
    let message = "GOAT apps are not running on this host.";
    let gone = || refusal(ErrorCode::Unavailable, "not_supported", message);
    AppsHub::of(&host.options().data_dir).ok_or_else(gone)
}

/// Showing and hiding the window of an app is part of using it, as its tools are. Every other action changes what is
/// installed here.
fn is_use(action: &str) -> bool {
    matches!(action, "open" | "close")
}

/// Only a conversation that this machine's owner, or a bot of theirs, has here. The first check is the one of every tool
/// that manages this machine. The second also leaves out what somebody outside asked for ([behind_run]). Neither holds for
/// an `action` that only uses an app, in a run that may use apps anyway ([in_full_access]).
async fn owner_only(
    host: &Host,
    caller: &Caller,
    action: Option<&str>,
) -> Result<(), Box<SurfaceError>> {
    const ACTION: &str = "Managing GOAT apps";
    if action.is_some_and(is_use) && in_full_access(host, caller).is_some() {
        return Ok(());
    }
    authorize_local_owner(host, caller, ACTION)?;
    if let GoatAppCaller::LocalAgent | GoatAppCaller::Bot = behind_run(host, caller).await {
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
    if is_use(&call.action) && in_full_access(host, caller).is_some() {
        // Nobody is asked. A run that was stopped meanwhile still shows nothing.
        let run = crate::control::gate::check_live_write(host, caller, MANAGE).await?;
        // The person may have taken the access back while this waited.
        return match in_full_access(host, caller) {
            Some(_) => Ok(Some(run)),
            None => Err(crate::grants::mode_changed()),
        };
    }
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
    let call = decode(args.clone());
    let action = call.as_ref().ok().map(|call| call.action.as_str());
    owner_only(host, caller, action).await.map_err(refused)?;
    let mut call = call.map_err(refused)?;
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
                let mut done = call(host, &apps, caller, path, args.clone()).await;
                // Nothing has happened yet: the page of the app went before it saw the call, or the owner bound the
                // app's first secret, and now it counts who has a part in the run.
                if done.as_ref().is_err_and(|refused| refused.retryable) {
                    done = call(host, &apps, caller, path, args).await;
                }
                Ok(done.unwrap_or_else(|refused| (*refused).into()))
            }
            Err(gone) => Err((*gone).into()),
        },
    };
    done.unwrap_or_else(|refused| refused)
}

/// One try of a call of an app. Who calls is looked at again after a wait for the page, in which somebody from outside can
/// have got a part in the run, and the owner can have bound a secret. A run that was
/// stopped opens no page, and its call does not reach the app.
async fn call(
    host: &Host,
    apps: &Arc<AppsHub>,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Result<SurfaceResult, Box<SurfaceError>> {
    let thread = thread_of(host, caller);
    still_runs(host, caller)?;
    let mut user = user_of(host, apps, caller, path, &args).await;
    if apps.prepare(user.caller, thread, path, &args).await? {
        user = user_of(host, apps, caller, path, &args).await;
    }
    still_runs(host, caller)?;
    let slug = slug_in(path, &args);
    let done = apps.dispatch(user, thread, path, args).await;
    let (value, images) = app_page_control::or_directly(host, apps, caller, slug, done).await?;
    Ok(SurfaceResult::Ok {
        value,
        meta: None,
        images,
    })
}

/// Refuses the call of a run that has ended or is being stopped. An outside client has no run here.
fn still_runs(host: &Host, caller: &Caller) -> Result<(), Box<SurfaceError>> {
    let has_no_run = active_outside_client().is_some() || active_remote_mcp().is_some();
    let why = "The run ended before the app got this call, so the app did nothing.";
    (has_no_run || host.caller_live(caller))
        .then_some(())
        .ok_or_else(|| refusal(ErrorCode::FailedPrecondition, "no_active_run", why))
}

async fn for_owner(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Result<SurfaceResult, SurfaceResult> {
    let refused = |e: Box<SurfaceError>| SurfaceResult::from(*e);
    if path == LIST {
        owner_only(host, caller, None).await.map_err(refused)?;
        let apps = hub(host).map_err(refused)?;
        return Ok(answer(apps.list(args).await));
    }
    let call = decode(args);
    let action = call.as_ref().ok().map(|call| call.action.as_str());
    owner_only(host, caller, action).await.map_err(refused)?;
    let apps = hub(host).map_err(refused)?;
    let mut call = call.map_err(refused)?;
    let change = apps.describe(&mut call).await;
    let change = change.map_err(refused)?;
    let run = ask(host, caller, &call, change.as_deref()).await?;
    // Everything else of the run would wait for a download or for a window.
    let _run = run.filter(|_| {
        let action = call.action.as_str();
        !matches!(action, "install_github" | "update_sha" | "open" | "close")
    });
    let thread = thread_of(host, caller);
    Ok(answer(apps.manage(call, change, thread).await))
}

/// The thread whose page of an app a call means. An outside client without a thread of its own has none.
fn thread_of<'a>(host: &Host, caller: &'a Caller) -> Option<&'a str> {
    let card = host.store().card(&caller.thread_id);
    card.map(|_| caller.thread_id.as_str())
}

/// Who uses the app that a call is about. What somebody outside wrote must not make an app use a secret of the owner.
async fn user_of(
    host: &Host,
    apps: &Arc<AppsHub>,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> AppUser {
    let with_secrets = apps.touches_secrets(path, args).await;
    let caller = match with_secrets {
        true => behind_run(host, caller).await,
        false => who(host, caller).await,
    };
    AppUser {
        caller,
        with_secrets,
    }
}

/// The same for the page of an app.
pub(crate) async fn user_of_page(
    host: &Host,
    apps: &Arc<AppsHub>,
    caller: &Caller,
    app_id: &str,
) -> GoatAppCaller {
    match apps.has_secrets(app_id).await {
        true => behind_run(host, caller).await,
        false => who(host, caller).await,
    }
}

/// Who uses an app in this call. In a full-access run that is always the agent of the thread, whoever wrote to the run.
async fn who(host: &Host, caller: &Caller) -> GoatAppCaller {
    match in_full_access(host, caller) {
        Some(caller) => caller,
        None => behind_run(host, caller).await,
    }
}

/// The agent or bot of a full-access thread of the owner. What arrives there (a person steering, a report of a child or
/// of another machine, a channel message, a webhook) is data for a run that already has full access and takes no app
/// away from it. Only whose thread it is counts ([agent_of_owner]).
fn in_full_access(host: &Host, caller: &Caller) -> Option<GoatAppCaller> {
    let thread = &caller.thread_id;
    let own = host.store().card(thread)?;
    // A single turn can have less than its thread.
    let turn = format!("{thread}:{}", caller.run_id);
    let mode = crate::control::exec_approval::global_control_exec_policy_gate()
        .effective_turn_mode(&turn, &own.engine.runtime_mode);
    match mode {
        RuntimeMode::FullAccess => agent_of_owner(host, caller),
        _ => None,
    }
}

/// The agent or bot of a thread of the owner: none of an outside client, of a channel where others than the owner talk, of
/// a bot that is archived or not the owner's, or of a machine that may not start work here.
pub(crate) fn agent_of_owner(host: &Host, caller: &Caller) -> Option<GoatAppCaller> {
    let thread = &caller.thread_id;
    const NOTHING: BotSessionCapabilities = BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
    let is_remote = std::cell::Cell::new(false);
    let card = |id: &ThreadId| {
        let mut card = with_its_starter(host, host.store().card(id)?)?;
        match resolve_owning_bot_status(host, &card) {
            OwningBotResolution::Found(bot)
                if bot.archived_at.is_some()
                    || bot.trust_origin != BotTrustOrigin::LocalOwner
                    || effective_bot_capabilities(&bot) == NOTHING =>
            {
                return None;
            }
            OwningBotResolution::OrphanedBot => return None,
            OwningBotResolution::Found(_) | OwningBotResolution::NotABot => {}
        }
        if is_external_channel_thread_id(id.as_str()) && is_external_boundary(host, id) {
            return None;
        }
        let launch = card.launched_by.as_ref();
        if launch.is_some_and(|by| by.environment_id.is_some()) {
            let granted = remote_launch_personal_capabilities(host, id, false, true);
            granted.filter(|granted| *granted != NOTHING)?;
            is_remote.set(true);
            card.launched_by = None;
        }
        Some(card)
    };
    let found = caller_of(caller, card, |card| is_of_bot(host, card));
    // The ceiling of a thread below a remote launch is the boundary that was just checked in its place.
    let is_limited = !is_remote.get() && effective_thread_capabilities(host, thread) == NOTHING;
    (found != GoatAppCaller::ExternalAcp && !is_limited).then_some(found)
}

fn is_of_bot(host: &Host, card: &ThreadCard) -> bool {
    is_bot_work_caller(host, card)
        || !matches!(
            resolve_owning_bot_status(host, card),
            OwningBotResolution::NotABot
        )
}

/// `card` with the agent whose message began its thread as a link, when the thread was made without one or lost it: that
/// does not make it the owner's. None when neither the owner nor an agent known here began it. A schedule begins threads
/// for who made it. The threads of a bot and of a channel have checks of their own.
fn with_its_starter(host: &Host, mut card: ThreadCard) -> Option<ThreadCard> {
    let is_linked = card.parent.is_some()
        || card.launched_by.is_some()
        || card.side_chat_of.is_some()
        || card.forked_from.is_some();
    let is_of_bot = card.kind == ThreadKind::Bot || card.bot_id.is_some();
    if is_linked || is_of_bot || is_external_channel_thread_id(card.id.as_str()) {
        return Some(card);
    }
    let (lines, _) = host
        .store()
        .read_page(&card.id, BEGINNING as u64, BEGINNING)
        .ok()?;
    let first = lines.into_iter().find_map(|line| match line.event {
        LogEvent::InputAccepted(input) => Some(input),
        _ => None,
    })?;
    if first.from == InputSource::System && is_scheduled_firing_id(&first.client_request_id) {
        let tasks = host.scheduled_tasks();
        let tasks = tasks.store().lock().ok()?;
        let is_outside = tasks.has_outside_origin(card.id.as_str()).ok()?;
        return (!is_outside).then_some(card);
    }
    if !is_person_authored_input(&first) {
        card.side_chat_of = Some(first.sender_thread_id?);
    }
    Some(card)
}

/// Who stands behind a run. A thread that others than the owner reach counts as from outside, also when it is a bot's: a
/// guest of a channel talks there. So does a run of the owner's own thread that such a guest or an outside client has a
/// part in, directly or through other threads. When the owner speaks there again, that run is the owner's.
async fn behind_run(host: &Host, caller: &Caller) -> GoatAppCaller {
    let (thread, run) = (&caller.thread_id, &caller.run_id);
    if !lineage_owned(host, thread) || !is_inside_run(host, thread, run).await {
        return GoatAppCaller::ExternalAcp;
    }
    caller_of(
        caller,
        |thread| host.store().card(thread),
        |card| is_of_bot(host, card),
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

#[cfg(test)]
#[path = "goat_apps_tests.rs"]
mod tests;
