//! A session cannot reach external tools through another thread that its own bot may not use.
//!
//! A bot's limits on external servers follow its thread and everything that thread starts here. They do not follow a
//! prompt: text put into another thread's queue, or into a scheduled task, runs under the limits of whoever runs it.
//! Writes of that kind are refused when the other side may use more than the caller. Messages have their own check,
//! which can also ask the person (`evaluate_message_escalation`).

use goat2_contracts::{BotConnectorBindings, BotToolAllowlist, BotTools, BotToolsAll, ThreadCard};
use goat2_host_ports::core::mcp_ops::outside_client_for_caller;
use goat2_host_ports::scheduled_tasks::TaskRecord;
use goat2_host_ports::scheduled_tasks::edit::is_team_routine_prompt;

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult};
use crate::core::Host;
use crate::core::actor::{OwningBotResolution, resolve_owning_bot_status};

pub(crate) const REASON: &str = "session_scope_escalation";

/// What a thread may use on external servers.
#[derive(Debug, PartialEq)]
enum Reach {
    /// The limits of the owning bot; both None for a thread without a bot.
    Limits {
        servers: Option<BotTools>,
        connectors: Option<BotConnectorBindings>,
    },
    /// The thread's bot was deleted: no external server opens for it.
    Nothing,
}

const UNLIMITED: Reach = Reach::Limits {
    servers: None,
    connectors: None,
};

impl Reach {
    fn of_thread(host: &Host, card: &ThreadCard) -> Self {
        match resolve_owning_bot_status(host, card) {
            OwningBotResolution::Found(bot) => Self::Limits {
                // Skills open no server, so a limit on them does not count here.
                servers: bot.tools.map(|tools| BotTools {
                    mcp_servers: tools.mcp_servers,
                    skills: BotToolAllowlist::All(BotToolsAll::All),
                }),
                connectors: bot.connectors,
            },
            OwningBotResolution::OrphanedBot => Self::Nothing,
            OwningBotResolution::NotABot => UNLIMITED,
        }
    }

    fn of_caller(host: &Host, caller: &Caller) -> Self {
        // An outside client has no thread; its token's own scopes limit it.
        if outside_client_for_caller(caller).is_some() {
            return UNLIMITED;
        }
        host.store()
            .card(&caller.thread_id)
            .map_or(Self::Nothing, |card| Self::of_thread(host, &card))
    }

    /// Whether `other` may use something this one may not.
    fn is_exceeded_by(&self, other: &Self) -> bool {
        match (self, other) {
            (_, Self::Nothing) => false,
            (Self::Nothing, Self::Limits { .. }) => true,
            (
                Self::Limits {
                    servers,
                    connectors,
                },
                Self::Limits {
                    servers: other_servers,
                    connectors: other_connectors,
                },
            ) => {
                BotTools::narrowed(other_servers.as_ref(), servers.as_ref())
                    || BotConnectorBindings::narrowed(
                        other_connectors.as_ref(),
                        connectors.as_ref(),
                    )
            }
        }
    }
}

/// A write refused because it would leave the caller's limits; the text says why.
#[derive(Debug)]
pub(crate) struct WiderScope(&'static str);

impl From<WiderScope> for SurfaceError {
    fn from(refused: WiderScope) -> Self {
        Self::new(ErrorCode::PermissionDenied, REASON, refused.0, false)
    }
}

impl From<WiderScope> for SurfaceResult {
    fn from(refused: WiderScope) -> Self {
        SurfaceError::from(refused).into()
    }
}

/// Refuses when `target` may use external tools that the caller may not.
pub(crate) fn refuse_wider_thread(
    host: &Host,
    caller: &Caller,
    target: &ThreadCard,
) -> Result<(), WiderScope> {
    if target.id == caller.thread_id
        || !Reach::of_caller(host, caller).is_exceeded_by(&Reach::of_thread(host, target))
    {
        return Ok(());
    }
    Err(WiderScope(
        "That thread may use external tools that this bot may not, so this bot cannot decide what it runs.",
    ))
}

/// Refuses a caller with limits when nothing here can say what the other side may use.
fn refuse_limited(host: &Host, caller: &Caller, message: &'static str) -> Result<(), WiderScope> {
    if Reach::of_caller(host, caller).is_exceeded_by(&UNLIMITED) {
        return Err(WiderScope(message));
    }
    Ok(())
}

/// Refuses a caller with limits that names a thread or task of another machine.
pub(crate) fn refuse_other_machine(host: &Host, caller: &Caller) -> Result<(), WiderScope> {
    refuse_limited(
        host,
        caller,
        "This bot's external tools are limited, and this machine cannot check the limits on another one.",
    )
}

/// Refuses a caller with limits when the task it names cannot be read, so nothing says where it would run.
pub(crate) fn refuse_unread_task(host: &Host, caller: &Caller) -> Result<(), WiderScope> {
    refuse_limited(
        host,
        caller,
        "This task could not be read, so this bot's limits on external tools could not be checked. Try again.",
    )
}

/// The thread a scheduled task runs in and its prompt, as a write leaves them.
pub(crate) struct TaskReach<'a> {
    pub(crate) bound_thread: Option<&'a str>,
    pub(crate) prompt: &'a str,
}

impl<'a> TaskReach<'a> {
    pub(crate) fn stored(task: &'a TaskRecord) -> Self {
        Self {
            bound_thread: task.bound_thread_id.as_deref(),
            prompt: &task.prompt,
        }
    }
}

/// Refuses a scheduled task that would run outside the caller's limits: in a new thread without a bot, in a thread
/// that may use more, or as a team routine, whose steps go to other bots.
pub(crate) fn refuse_wider_task(
    host: &Host,
    caller: &Caller,
    task: TaskReach<'_>,
) -> Result<(), WiderScope> {
    if is_team_routine_prompt(task.prompt) {
        refuse_limited(
            host,
            caller,
            "A team routine gives work to other bots, which this bot's limited external tools do not allow.",
        )?;
    }
    let bound = task
        .bound_thread
        .and_then(|id| host.store().card(&goat2_contracts::ThreadId::new(id)));
    match bound {
        Some(card) => refuse_wider_thread(host, caller, &card),
        None => refuse_limited(
            host,
            caller,
            "This task would start a thread without this bot's limits on external tools. Create one that is bound to this thread instead.",
        ),
    }
}
