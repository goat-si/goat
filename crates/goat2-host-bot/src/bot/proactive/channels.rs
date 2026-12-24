//! The Slack and Discord channels the main bot watches: which connection reads one, whether one can be
//! added, and the log of what changed. Read only. Posting has its own rules in `drafts`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    ProactiveBotSettings, ProactiveChannelAddedBy, ProactiveSourceKind, ProactiveSourcesSettings,
};
use goat2_host_channels::discord_passive::{
    DiscordPassiveClient, DiscordPassiveError, DiscordPassiveMessage,
};
use goat2_host_channels::slack::tools::SlackToolIo;
use goat2_host_channels::watch::{PageMiss, ReadCheck, SlackWatch, WatchChannel, WatchError};
use goat2_host_core::channels::slack_runtime;
use goat2_host_core::core::Host;
use serde_json::Value;

use super::drafts::load_discord_passive_token;
use super::engine::now_ms;
use super::synthesis::{quoted, without_addresses};
use crate::bot::HostBots;

/// The Discord token typed in Settings, as a connection beside the connected bots.
pub(super) const SETTINGS_TOKEN: &str = "discord-passive";
const HISTORY_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_NAME: usize = 80;

/// The connected Slack and Discord accounts, read only. Tests put a fake in its place.
#[async_trait]
pub(crate) trait Platforms: Send + Sync {
    /// Connections that can read now, the one to prefer first.
    fn connections(&self, host: &Host, source: ProactiveSourceKind) -> Vec<String>;
    async fn find(
        &self,
        host: &Host,
        source: ProactiveSourceKind,
        connection: &str,
        id: &str,
    ) -> Result<WatchChannel, WatchError>;
    async fn check_read(
        &self,
        host: &Host,
        source: ProactiveSourceKind,
        connection: &str,
        id: &str,
    ) -> Result<ReadCheck, WatchError>;
    /// Public channels the bot is in (Slack) or sees (Discord).
    async fn public(
        &self,
        host: &Host,
        source: ProactiveSourceKind,
        connection: &str,
    ) -> Result<Vec<WatchChannel>, WatchError>;
    /// One page of a Slack channel, as `slack/channel_history` answers it.
    async fn slack_page(
        &self,
        host: &Host,
        connection: &str,
        params: Value,
    ) -> Result<Value, PageMiss>;
    /// New messages of a Discord channel, oldest first. None when it failed.
    async fn discord_messages(
        &self,
        host: &Host,
        connection: &str,
        id: &str,
        after: Option<&str>,
        limit: u8,
    ) -> Option<Vec<DiscordPassiveMessage>>;
}

/// The host's real connections.
struct Connected;

/// A Slack transport, with what keeps it alive.
enum SlackHold {
    Socket(Arc<dyn slack_runtime::SlackRuntimeHandle>, u64),
    OneClick(Arc<dyn SlackToolIo>, u64),
}

fn slack_hold(host: &Host, connection: &str) -> Option<SlackHold> {
    if let Some((io, lease)) = host
        .bot_channels()
        .and_then(|channels| channels.managed_slack_io(connection))
    {
        return Some(SlackHold::OneClick(io, lease));
    }
    let socket = slack_runtime::runtime(host).filter(|rt| rt.serves())?;
    let lease = socket
        .tools()
        .running
        .iter()
        .find(|c| c.connection_id == connection)?
        .lease_seq;
    Some(SlackHold::Socket(socket, lease))
}

/// Runs `$body` with a [SlackWatch] over the held transport.
macro_rules! with_slack {
    ($hold:expr, $connection:expr, |$watch:ident| $body:expr) => {
        match $hold {
            SlackHold::OneClick(io, lease_seq) => {
                let $watch = SlackWatch {
                    io: &*io,
                    connection_id: $connection,
                    lease_seq,
                };
                $body.await
            }
            SlackHold::Socket(socket, lease_seq) => {
                let tools = socket.tools();
                let $watch = SlackWatch {
                    io: tools.slot,
                    connection_id: $connection,
                    lease_seq,
                };
                $body.await
            }
        }
    };
}

/// A channel seen only through the token of Settings: that client reads messages and knows neither
/// names nor who else sees the channel.
async fn token_check(host: &Host, id: &str) -> Result<ReadCheck, WatchError> {
    let (Ok(Some(token)), Ok(client)) = (
        load_discord_passive_token(host),
        DiscordPassiveClient::new(),
    ) else {
        return Err(WatchError::Unavailable);
    };
    match client
        .fetch_messages_after(token.expose(), id, None, 1)
        .await
    {
        Ok(_) => Ok(ReadCheck::Confirmed),
        Err(
            DiscordPassiveError::InvalidInput { .. }
            | DiscordPassiveError::NotFound { .. }
            | DiscordPassiveError::Unauthorized { .. }
            | DiscordPassiveError::Rejected { .. },
        ) => Err(WatchError::NotFound),
        Err(DiscordPassiveError::RateLimited { .. } | DiscordPassiveError::Ambiguous { .. }) => {
            Ok(ReadCheck::Unconfirmed)
        }
    }
}

#[async_trait]
impl Platforms for Connected {
    fn connections(&self, host: &Host, source: ProactiveSourceKind) -> Vec<String> {
        let channels = host.bot_channels().filter(|_| host.bot_channels_enabled());
        match source {
            ProactiveSourceKind::Slack => {
                let mut running: Vec<String> = channels
                    .map(|m| m.managed_slack_running())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|c| c.connection_id)
                    .collect();
                if let Some(socket) = slack_runtime::runtime(host).filter(|rt| rt.serves()) {
                    let tools = socket.tools();
                    running.extend(tools.running.iter().map(|c| c.connection_id.clone()));
                }
                running.sort();
                running.dedup();
                running.sort_by_key(|id| id != slack_runtime::DEFAULT_CONNECTION_ID);
                running
            }
            ProactiveSourceKind::Discord => {
                let mut running = channels
                    .map(|m| m.discord_tools().watch_connections())
                    .unwrap_or_default();
                if matches!(load_discord_passive_token(host), Ok(Some(_))) {
                    running.push(SETTINGS_TOKEN.to_owned());
                }
                running
            }
            ProactiveSourceKind::Threads | ProactiveSourceKind::Github => Vec::new(),
        }
    }

    async fn find(
        &self,
        host: &Host,
        source: ProactiveSourceKind,
        connection: &str,
        id: &str,
    ) -> Result<WatchChannel, WatchError> {
        if source == ProactiveSourceKind::Slack {
            let hold = slack_hold(host, connection).ok_or(WatchError::Unavailable)?;
            return with_slack!(hold, connection, |watch| watch.find(id));
        }
        if connection == SETTINGS_TOKEN {
            token_check(host, id).await?;
            return Ok(WatchChannel {
                id: id.to_owned(),
                name: String::new(),
                public: false,
            });
        }
        let channels = host.bot_channels().ok_or(WatchError::Unavailable)?;
        channels.discord_tools().watch_find(connection, id).await
    }

    async fn check_read(
        &self,
        host: &Host,
        source: ProactiveSourceKind,
        connection: &str,
        id: &str,
    ) -> Result<ReadCheck, WatchError> {
        if source == ProactiveSourceKind::Slack {
            let hold = slack_hold(host, connection).ok_or(WatchError::Unavailable)?;
            return with_slack!(hold, connection, |watch| watch.check_read(id));
        }
        if connection == SETTINGS_TOKEN {
            return token_check(host, id).await;
        }
        let channels = host.bot_channels().ok_or(WatchError::Unavailable)?;
        channels
            .discord_tools()
            .watch_check_read(connection, id)
            .await
    }

    async fn public(
        &self,
        host: &Host,
        source: ProactiveSourceKind,
        connection: &str,
    ) -> Result<Vec<WatchChannel>, WatchError> {
        if source == ProactiveSourceKind::Slack {
            let hold = slack_hold(host, connection).ok_or(WatchError::Unavailable)?;
            let facts = match &hold {
                SlackHold::OneClick(..) => host
                    .bot_channels()
                    .map(|m| m.slack().tool_connection(connection)),
                SlackHold::Socket(socket, _) => Some(socket.manager().tool_connection(connection)),
            }
            .ok_or(WatchError::Unavailable)?;
            let scope = (facts.channel_scope == goat2_contracts::SlackChannelScope::Listed)
                .then_some(facts.allowed_channel_ids.as_slice());
            return with_slack!(hold, connection, |watch| watch.joined_public(scope));
        }
        if connection == SETTINGS_TOKEN {
            return Ok(Vec::new());
        }
        let channels = host.bot_channels().ok_or(WatchError::Unavailable)?;
        channels.discord_tools().watch_public(connection).await
    }

    async fn slack_page(
        &self,
        host: &Host,
        connection: &str,
        params: Value,
    ) -> Result<Value, PageMiss> {
        let hold = slack_hold(host, connection).ok_or(PageMiss::Later)?;
        with_slack!(hold, connection, |watch| watch
            .page(params, HISTORY_TIMEOUT))
    }

    async fn discord_messages(
        &self,
        host: &Host,
        connection: &str,
        id: &str,
        after: Option<&str>,
        limit: u8,
    ) -> Option<Vec<DiscordPassiveMessage>> {
        if connection == SETTINGS_TOKEN {
            let token = load_discord_passive_token(host).ok().flatten()?;
            let client = DiscordPassiveClient::new().ok()?;
            return client
                .fetch_messages_after(token.expose(), id, after, limit)
                .await
                .ok();
        }
        host.bot_channels()?
            .discord_tools()
            .watch_messages(connection, id, after, limit)
            .await
            .ok()
    }
}

/// Where [Platforms] is kept.
pub(crate) struct PlatformsSlot(std::sync::Mutex<Arc<dyn Platforms>>);

impl Default for PlatformsSlot {
    fn default() -> Self {
        Self(std::sync::Mutex::new(Arc::new(Connected)))
    }
}

impl std::fmt::Debug for PlatformsSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PlatformsSlot")
    }
}

impl PlatformsSlot {
    pub(crate) fn get(&self) -> Arc<dyn Platforms> {
        super::lock(&self.0).clone()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set(&self, platforms: Arc<dyn Platforms>) {
        *super::lock(&self.0) = platforms;
    }
}

pub(super) fn platforms(host: &Host) -> Arc<dyn Platforms> {
    host.bot_services().proactive.platforms.get()
}

/// Whether a draft reply to `connection` has a sender (`drafts.rs`). The others are read only.
pub(super) fn can_draft(host: &Host, source: ProactiveSourceKind, connection: &str) -> bool {
    match source {
        ProactiveSourceKind::Slack => slack_runtime::runtime(host).is_some_and(|rt| {
            rt.tools()
                .default_running()
                .is_some_and(|c| c.connection_id == connection)
        }),
        ProactiveSourceKind::Discord => connection == SETTINGS_TOKEN,
        ProactiveSourceKind::Threads | ProactiveSourceKind::Github => false,
    }
}

/// The connection that reads a listed channel: the one it was added on, while it runs. One typed in
/// Settings, or whose connection is gone, uses the usual reader or the first that knows it.
pub(super) async fn reader(
    host: &Host,
    source: ProactiveSourceKind,
    sources: &ProactiveSourcesSettings,
    id: &str,
    running: &[String],
) -> Option<String> {
    let added_on = sources
        .channel(source, id)
        .and_then(|channel| channel.connection_id.as_ref());
    if let Some(connection) = added_on.filter(|c| running.contains(c)) {
        return Some(connection.clone());
    }
    if added_on.is_none() {
        let usual = match source {
            ProactiveSourceKind::Slack => slack_runtime::DEFAULT_CONNECTION_ID,
            _ => SETTINGS_TOKEN,
        };
        if running.iter().any(|c| c == usual) {
            return Some(usual.to_owned());
        }
        if let [only] = running {
            return Some(only.clone());
        }
    }
    let platforms = platforms(host);
    for connection in running {
        if platforms.find(host, source, connection, id).await.is_ok() {
            return Some(connection.clone());
        }
    }
    None
}

/// A channel that can be added, and how sure its reading is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    pub source: ProactiveSourceKind,
    pub connection: String,
    pub channel: WatchChannel,
    pub read: ReadCheck,
}

/// Finds a channel on `connection`, or on the first running one that can read it.
pub(super) async fn look_up(
    host: &Host,
    source: ProactiveSourceKind,
    connection: Option<&str>,
    id: &str,
) -> Result<Found, Refusal> {
    let platforms = platforms(host);
    let running = platforms.connections(host, source);
    let asked: Vec<&String> = running
        .iter()
        .filter(|c| connection.is_none_or(|wanted| wanted == *c))
        .collect();
    if asked.is_empty() {
        return Err(match connection {
            Some(_) if !running.is_empty() => Refusal::new(
                "connection_unknown",
                format!(
                    "no running connection has that id. Running: {}",
                    running.join(", ")
                ),
            ),
            _ => Refusal::new(
                "not_connected",
                format!(
                    "{} is not connected on this machine. The person connects it once in Settings > Channels",
                    platform_name(source)
                ),
            ),
        });
    }
    let mut why = WatchError::NotFound;
    for connection in asked {
        let found = match platforms.find(host, source, connection, id).await {
            Ok(channel) => platforms
                .check_read(host, source, connection, id)
                .await
                .map(|read| Found {
                    source,
                    connection: connection.clone(),
                    channel,
                    read,
                }),
            Err(error) => Err(error),
        };
        match found {
            Ok(found) => return Ok(found),
            // What a connection that knows the channel says is worth more than "not found".
            Err(error) if why == WatchError::NotFound => why = error,
            Err(_) => {}
        }
    }
    Err(Refusal::from_watch(source, id, &why))
}

/// Why a change is refused, for the bot to act on or to tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Refusal {
    pub reason: &'static str,
    pub message: String,
    pub retryable: bool,
}

impl Refusal {
    pub fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            retryable: false,
        }
    }

    fn from_watch(source: ProactiveSourceKind, id: &str, error: &WatchError) -> Self {
        let platform = platform_name(source);
        match error {
            WatchError::NotFound => Self::new(
                "channel_not_found",
                format!(
                    "no connected {platform} account sees the channel {id}. Use an id from {}. The bot must be invited to a private channel first",
                    match source {
                        ProactiveSourceKind::Slack => "slack.channels_list",
                        _ => "discord.channels_list",
                    }
                ),
            ),
            WatchError::Direct => Self::new(
                "direct_message",
                "direct and group messages are never watched",
            ),
            WatchError::Archived => Self::new("channel_archived", "that channel is archived"),
            WatchError::NotMember { public: true } => Self::new(
                "not_in_channel",
                "the bot is not in that public channel yet. Joining shows in the channel: when the person asked for this channel, call slack.join and add it again",
            ),
            WatchError::NotMember { public: false } => Self::new(
                "not_in_channel",
                "the bot is not in that channel. Ask the person to invite it there with /invite, then add it again",
            ),
            WatchError::NoMessages => Self::new(
                "no_messages",
                "that kind of channel has no messages of its own. Pick a text channel or a thread",
            ),
            WatchError::Unreadable(why) => Self::new("channel_unreadable", *why),
            WatchError::Unavailable => Self {
                retryable: true,
                ..Self::new(
                    "platform_unavailable",
                    format!("{platform} did not answer. Nothing was changed; try again"),
                )
            },
        }
    }
}

impl From<String> for Refusal {
    fn from(message: String) -> Self {
        Self::new("invalid_request", message)
    }
}

impl From<&str> for Refusal {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

pub(super) fn platform_name(source: ProactiveSourceKind) -> &'static str {
    match source {
        ProactiveSourceKind::Slack => "Slack",
        ProactiveSourceKind::Discord => "Discord",
        ProactiveSourceKind::Github => "GitHub",
        ProactiveSourceKind::Threads => "Threads",
    }
}

/// A channel's name on one short line that cannot open a link, a code block or a data section.
pub(super) fn clean_name(name: &str) -> String {
    without_addresses(&quoted(name.trim().trim_start_matches('#'), MAX_NAME))
}

/// `#name`, or the id of a channel whose name is not known.
pub(super) fn label(
    sources: &ProactiveSourcesSettings,
    source: ProactiveSourceKind,
    id: &str,
) -> String {
    let name = sources
        .channel(source, id)
        .and_then(|channel| channel.name.as_deref())
        .map(clean_name)
        .filter(|name| !name.is_empty());
    name.map_or_else(|| id.to_owned(), |name| format!("#{name}"))
}

/// What Korean writes right after a name ("#공지도 봐줘").
const PARTICLES: [&str; 26] = [
    "은", "는", "이", "가", "을", "를", "도", "만", "에", "의", "로", "으로", "랑", "이랑", "과",
    "와", "에서", "부터", "까지", "채널", "요", "이요", "이나", "하고", "한테", "처럼",
];

/// Whether `text` names the channel: its id, `#name`, or a whole name of several words such as
/// `deal-room`. A name of one word ("design") is often just a word, so it needs its `#`.
pub(super) fn names_channel(text: &str, name: &str, id: &str) -> bool {
    let text = text.to_lowercase();
    let part_of_word = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    // Whether the name ends here. After a Korean one only a particle may follow, or "#디자인팀" would
    // name "디자인". After a Latin one ("#eng도") another script cannot be part of it.
    let ends = |needle: &str, rest: &str| {
        let more: String = rest.chars().take_while(|c| part_of_word(*c)).collect();
        match more.chars().next() {
            None => true,
            Some(c) if c.is_ascii() => false,
            Some(_) if needle.is_ascii() => true,
            // Japanese writes on without a space ("#開発も見て").
            Some(c) => "もをはがにでと".contains(c) || PARTICLES.contains(&more.as_str()),
        }
    };
    let found = |needle: &str, marked: bool| {
        !needle.is_empty()
            && text.match_indices(needle).any(|(at, _)| {
                let before = text[..at].chars().next_back();
                before.is_none_or(|c| !part_of_word(c))
                    && (!marked || before == Some('#'))
                    && ends(needle, &text[at + needle.len()..])
            })
    };
    let name = name.trim().trim_start_matches('#').to_lowercase();
    found(&id.to_lowercase(), false) || found(&name, !name.contains(['-', '_']))
}

/// The keys (`slack:<id>`, `discord:<id>`) of the channels that are read now.
pub(super) fn read_keys(settings: &ProactiveBotSettings) -> Vec<String> {
    ProactiveSourceKind::CHANNEL_SOURCES
        .into_iter()
        .flat_map(|source| {
            settings
                .sources
                .channel_ids(source)
                .iter()
                .filter(move |id| settings.reads_channel(source, id))
                .filter_map(move |id| source.channel_key(id))
        })
        .collect()
}

/// What the log compares: every listed channel, and the two source switches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Logged {
    channels: BTreeMap<(&'static str, String), Seen>,
    slack: bool,
    discord: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    label: String,
    by_bot: bool,
    muted: bool,
}

impl Logged {
    pub(super) fn of(settings: &ProactiveBotSettings) -> Self {
        let sources = &settings.sources;
        let mut channels = BTreeMap::new();
        for source in ProactiveSourceKind::CHANNEL_SOURCES {
            for id in sources.channel_ids(source) {
                let key = source.channel_key(id);
                channels.insert(
                    (platform_name(source), id.clone()),
                    Seen {
                        label: label(sources, source, id),
                        by_bot: sources
                            .channel(source, id)
                            .is_some_and(|c| c.added_by == ProactiveChannelAddedBy::Bot),
                        muted: key.is_some_and(|key| settings.muted_channels.contains(&key)),
                    },
                );
            }
        }
        Self {
            channels,
            slack: sources.slack_enabled,
            discord: sources.discord_enabled,
        }
    }

    /// One line per change, in the past tense.
    pub(super) fn changes(&self, after: &Self) -> Vec<String> {
        let mut lines = Vec::new();
        for (platform, was, is) in [
            ("Slack", self.slack, after.slack),
            ("Discord", self.discord, after.discord),
        ] {
            if was != is {
                lines.push(format!(
                    "Turned {platform} reading {}",
                    if is { "on" } else { "off" }
                ));
            }
        }
        for (key, now) in &after.channels {
            let what = format!("{} {}", key.0, now.label);
            match self.channels.get(key) {
                None if now.by_bot => {
                    lines.push(format!("Started watching {what} (chosen by GOAT)"))
                }
                None => lines.push(format!("Started watching {what}")),
                Some(was) if was.muted != now.muted => lines.push(format!(
                    "{} {what}",
                    if now.muted { "Muted" } else { "Unmuted" }
                )),
                Some(_) => {}
            }
        }
        for (key, was) in &self.channels {
            if !after.channels.contains_key(key) {
                lines.push(format!("Stopped watching {} {}", key.0, was.label));
            }
        }
        lines
    }
}

/// Writes what changed since the last call to the activity log, whoever changed it: the chat, first
/// channels, Settings or a phone. `before` is the state to compare with when none was seen yet.
/// While proactive is off and was never used there is no log to write to, and nothing is read.
pub(super) fn log_changes(host: &Host, before: Option<&ProactiveBotSettings>) {
    let state = &host.bot_services().proactive;
    let lines = {
        let mut logged = super::lock(&state.logged);
        // Read under the lock, so two callers cannot log an older state after a newer one.
        let now = Logged::of(&host.settings_store().get().proactive_bot);
        let was = logged.take().or_else(|| before.map(Logged::of));
        let lines = was.map(|was| was.changes(&now)).unwrap_or_default();
        *logged = Some(now);
        lines
    };
    if lines.is_empty() {
        return;
    }
    let store = state.opened().or_else(|| {
        let kept = has_store(&host.options().data_dir);
        kept.then(|| state.store(host).ok()).flatten()
    });
    let Some(store) = store else { return };
    let bot = super::engine::main_target(host).map_or_else(|_| "goat".into(), |(id, _)| id);
    if let Err(error) = store.record_channel_changes(bot.as_str(), &lines, now_ms()) {
        tracing::warn!(%error, "channel change not written to the activity log");
    }
}

fn has_store(data_dir: &Path) -> bool {
    data_dir.join(super::store::FILE).exists()
}

#[cfg(test)]
#[path = "channels_tests.rs"]
mod tests;
