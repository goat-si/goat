//! Live provenance of a thread's external messages: the notes of a turn or steer and the channel
//! rule of a session. The host hands over its parts through [ChannelProvenanceHost].

use std::sync::Arc;

use goat2_contracts::{BotSessionCapabilities, InputSource, QueuedInput, ThreadId};
use goat2_host_channels::provenance::{
    ChannelCallerAccess, ExternalMessageProvenance, ReadTools, ReplyDelivery,
    SESSION_RULE_DEADLINE, TOOL_CHECK_DEADLINE, bounded_check, is_external_source, live_provenance,
    resolve_read_tools,
};
use goat2_host_channels::slack::SlackChannelManager;
use goat2_host_channels::slack::tools::{SlackCaller, SlackToolRuntime, accepted_target};
use goat2_host_channels::unified_manager::UnifiedBotChannelsManager;
use goat2_host_store::ThreadStore;

use super::slack_origin::{self, ChannelOrigin, SlackOrigin};

/// The host parts provenance reads.
pub trait ChannelProvenanceHost: Clone + Send + Sync + 'static {
    fn thread_store(&self) -> Arc<dyn ThreadStore>;
    /// Who a channel tool call of the thread works for, as the tool executors decide it.
    fn channel_caller(&self, id: &ThreadId) -> (SlackCaller, BotSessionCapabilities);
    fn slack_manager(&self) -> Option<Arc<SlackChannelManager>>;
    fn with_slack_tools<T>(&self, with: impl FnOnce(Option<SlackToolRuntime<'_>>) -> T) -> T;
    /// The bot channels, while they are turned on.
    fn channels(&self) -> Option<Arc<UnifiedBotChannelsManager>>;
}

fn caller_access(host: &impl ChannelProvenanceHost, id: &ThreadId) -> ChannelCallerAccess {
    let (caller, caps) = host.channel_caller(id);
    let slack = match slack_origin::resolve(host.thread_store().as_ref(), id) {
        SlackOrigin::Conversation(source) => accepted_target(&source),
        SlackOrigin::Local | SlackOrigin::Denied => None,
    };
    ChannelCallerAccess::of(&caller, slack.as_ref(), caps)
}

/// The tools that read the room of each of `sources`. Reads stores.
fn read_tools(
    host: &impl ChannelProvenanceHost,
    id: &ThreadId,
    sources: &[InputSource],
) -> Vec<ReadTools> {
    let access = caller_access(host, id);
    let channels = host.channels();
    host.with_slack_tools(|slack| {
        sources
            .iter()
            .map(|source| {
                let tools = resolve_read_tools(source, slack.as_ref(), channels.as_deref(), access);
                ReadTools::Checked(tools)
            })
            .collect()
    })
}

/// Runs `with` over the Slack managers whose remembered names a note may show.
fn with_slack_managers<T>(
    host: &impl ChannelProvenanceHost,
    with: impl FnOnce(&[&SlackChannelManager]) -> T,
) -> T {
    let (socket, channels) = (host.slack_manager(), host.channels());
    let managers: Vec<&SlackChannelManager> = socket
        .as_deref()
        .into_iter()
        .chain(channels.iter().map(|m| &**m.slack()))
        .collect();
    with(&managers)
}

/// Live provenance of each external input of a turn or steer, None for the others. An external
/// input is only ever admitted by a channel bridge, which posts the answer back to its room.
pub async fn of_batch(
    host: &impl ChannelProvenanceHost,
    id: &ThreadId,
    batch: &[QueuedInput],
) -> Vec<Option<ExternalMessageProvenance>> {
    let sources: Vec<InputSource> = batch
        .iter()
        .map(|q| &q.source)
        .filter(|source| is_external_source(source))
        .cloned()
        .collect();
    if sources.is_empty() {
        return vec![None; batch.len()];
    }
    let count = sources.len();
    let (checker, thread) = (host.clone(), id.clone());
    let mut tools = bounded_check(TOOL_CHECK_DEADLINE, move || {
        read_tools(&checker, &thread, &sources)
    })
    .await
    .unwrap_or_else(|| vec![ReadTools::NotChecked; count])
    .into_iter();
    with_slack_managers(host, |slack| {
        batch
            .iter()
            .map(|q| {
                let tools = is_external_source(&q.source).then(|| tools.next())??;
                live_provenance(&q.source, slack, tools, ReplyDelivery::Automatic)
            })
            .collect()
    })
}

/// The channel rule of a new session: the external conversation the thread belongs to, or the
/// connected platforms of an owner conversation. None (no rule) when the stores do not answer in
/// time, so a session never gets the owner's rule by default.
pub async fn session_rule(host: &impl ChannelProvenanceHost, id: &ThreadId) -> Option<String> {
    let (host, id) = (host.clone(), id.clone());
    bounded_check(SESSION_RULE_DEADLINE, move || session_rule_now(&host, &id))
        .await
        .flatten()
}

fn session_rule_now(host: &impl ChannelProvenanceHost, id: &ThreadId) -> Option<String> {
    let origin = slack_origin::resolve_channel_origin(host.thread_store().as_ref(), id);
    match &origin {
        ChannelOrigin::Denied => None,
        ChannelOrigin::External { source, .. } => {
            let tools = read_tools(host, id, std::slice::from_ref(source)).pop()?;
            with_slack_managers(host, |slack| origin.session_rule(slack, tools))
        }
        ChannelOrigin::Local => {
            let channels = host.channels();
            host.with_slack_tools(|slack| {
                goat2_host_channels::agent_rule::workspace_session_rule(slack, channels.as_deref())
            })
        }
    }
}
