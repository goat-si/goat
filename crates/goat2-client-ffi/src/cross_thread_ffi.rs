//! UniFFI facade for messages between threads: the cards of the threads a turn reached with titles from the loaded feed,
//! and the bot a typed "@name" means. Synchronous, without a request, and panic-contained wherever a rule runs.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use goat2_client_core::composer_subagent as core;

use crate::composer_subagent_ffi::{
    FfiComposerContextRecordInput, FfiTurnThreadItemInput, FfiTurnThreadTarget,
};

/// What one loaded feed row says about another thread.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFeedThreadName {
    pub thread_id: String,
    pub title: Option<String>,
    /// Name of the machine the thread is on, when the row says so.
    #[uniffi(default = None)]
    pub host: Option<String>,
    #[uniffi(default = None)]
    pub node_id: Option<String>,
    /// The title is only what a message calls its sender. A real title goes before it.
    #[uniffi(default = false)]
    pub is_sender_label: bool,
}

/// One loaded feed row, in feed order. Rows that say nothing about another thread can be left out.
#[allow(clippy::large_enum_variant)] // discipline-allow: suppression-reason UniFFI enum variants cannot be boxed
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCrossThreadFeedEntry {
    /// A dynamic_tool or thread_created item. output_json is the output, or outputMeta when the output was left out.
    Item { item: FfiTurnThreadItemInput },
    /// The text of a message the host or an agent wrote, such as a child thread's report. Never a person's message:
    /// a person can paste a report header.
    HostMessage { text: String },
    /// A row the app already read, such as a subagent, a bot card or the sender of a message.
    Name { name: FfiFeedThreadName },
}

impl From<FfiCrossThreadFeedEntry> for core::CrossThreadFeedEntry {
    fn from(v: FfiCrossThreadFeedEntry) -> Self {
        match v {
            FfiCrossThreadFeedEntry::Item { item } => Self::Item(Box::new(item.into())),
            FfiCrossThreadFeedEntry::HostMessage { text } => Self::HostMessage(text),
            FfiCrossThreadFeedEntry::Name { name } => Self::Name(core::FeedThreadName {
                thread_id: name.thread_id,
                title: name.title,
                host: name.host,
                node_id: name.node_id,
                is_sender_label: name.is_sender_label,
            }),
        }
    }
}

fn core_entries(entries: Vec<FfiCrossThreadFeedEntry>) -> Vec<core::CrossThreadFeedEntry> {
    entries.into_iter().map(Into::into).collect()
}

/// The threads each run started or messaged, one card per thread, with every title the loaded feed can give.
#[uniffi::export]
pub fn collect_cross_thread_targets(
    entries: Vec<FfiCrossThreadFeedEntry>,
) -> Vec<FfiTurnThreadTarget> {
    catch_unwind(AssertUnwindSafe(|| {
        core::collect_cross_thread_targets(&core_entries(entries))
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or_default()
}

/// Titles of other threads that the loaded feed itself names, for rows other than the cards. Build it when the feed
/// changes and keep it until then.
#[derive(uniffi::Object)]
pub struct FeedThreadTitleIndexHandle {
    inner: core::FeedThreadTitleIndex,
}

#[uniffi::export]
impl FeedThreadTitleIndexHandle {
    #[uniffi::constructor]
    pub fn new(entries: Vec<FfiCrossThreadFeedEntry>) -> Arc<Self> {
        let inner = catch_unwind(AssertUnwindSafe(|| {
            core::FeedThreadTitleIndex::build(&core_entries(entries))
        }))
        .unwrap_or_default();
        Arc::new(Self { inner })
    }

    /// The newest title the feed gives the thread. The id can carry its machine (env::id, goat2-remote:node:id). A
    /// machine named here has to match the one the feed names.
    pub fn title_of(
        &self,
        thread_id: String,
        host: Option<String>,
        node_id: Option<String>,
    ) -> Option<String> {
        catch_unwind(AssertUnwindSafe(|| {
            self.inner
                .title_of(&thread_id, host.as_deref(), node_id.as_deref())
                .map(str::to_owned)
        }))
        .ok()
        .flatten()
    }
}

/// A bot a message can be written to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAddressableBot {
    /// The bot's id, with or without the machine in front (env::id).
    pub bot_id: String,
    pub name: String,
}

impl From<FfiAddressableBot> for core::AddressableBot {
    fn from(v: FfiAddressableBot) -> Self {
        Self {
            bot_id: v.bot_id,
            name: v.name,
        }
    }
}

/// Who a hand-typed message is written to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTypedBotAddress {
    /// Nobody else: the message stays in its chat.
    StayInChat,
    /// Another bot, with the id it was passed in with. text is the message without the address.
    Bot {
        bot_id: String,
        name: String,
        text: String,
    },
    /// A name that no bot has, with its "@". Refuse to send, because the wrong bot would read the message.
    Unknown { handle: String },
    /// A name that several bots have, with its "@". Refuse to send too: the person picks one from the menu.
    Ambiguous { handle: String },
}

impl From<core::TypedBotAddress> for FfiTypedBotAddress {
    fn from(v: core::TypedBotAddress) -> Self {
        match v {
            core::TypedBotAddress::StayInChat => Self::StayInChat,
            core::TypedBotAddress::Bot { bot_id, name, text } => Self::Bot { bot_id, name, text },
            core::TypedBotAddress::Unknown { handle } => Self::Unknown { handle },
            core::TypedBotAddress::Ambiguous { handle } => Self::Ambiguous { handle },
        }
    }
}

/// A name with the particle that addresses it, such as "GOAT" and "에게만".
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiKoreanAddress {
    pub name: String,
    pub particle: String,
}

fn core_bots(bots: Vec<FfiAddressableBot>) -> Vec<core::AddressableBot> {
    bots.into_iter().map(Into::into).collect()
}

/// Reads a message that starts with "@name", Korean particles included. The longest name a bot has wins. other_names are
/// what else an "@" can stand for in this chat, such as machine names.
#[uniffi::export]
pub fn read_typed_bot_address(
    text: String,
    bots: Vec<FfiAddressableBot>,
    current_bot_id: Option<String>,
    other_names: Vec<String>,
) -> FfiTypedBotAddress {
    catch_unwind(AssertUnwindSafe(|| {
        core::read_typed_bot_address(
            &text,
            &core_bots(bots),
            current_bot_id.as_deref(),
            &other_names,
        )
        .into()
    }))
    .unwrap_or(FfiTypedBotAddress::StayInChat)
}

/// The one bot a typed handle names, with or without "@" and a "to" particle. None when several bots have the name.
#[uniffi::export]
pub fn find_addressed_bot(
    handle: String,
    bots: Vec<FfiAddressableBot>,
) -> Option<FfiAddressableBot> {
    catch_unwind(AssertUnwindSafe(|| {
        core::find_addressed_bot(&handle, &core_bots(bots)).map(|bot| FfiAddressableBot {
            bot_id: bot.bot_id,
            name: bot.name,
        })
    }))
    .ok()
    .flatten()
}

/// The name in front of a "to" particle at the end of text: 에게, 한테 or 께, also with 만, 도 or 는. 에게서 and 한테서
/// are none.
#[uniffi::export]
pub fn korean_address(text: String) -> Option<FfiKoreanAddress> {
    catch_unwind(AssertUnwindSafe(|| {
        core::korean_address(&text).map(|address| FfiKoreanAddress {
            name: address.name,
            particle: address.particle,
        })
    }))
    .ok()
    .flatten()
}

/// The handle a bot is addressed with: its name with hyphens for spaces, else its id, else "bot".
#[uniffi::export]
pub fn format_bot_handle(name: String, bot_id: String) -> String {
    catch_unwind(AssertUnwindSafe(|| core::format_bot_handle(&name, &bot_id)))
        .unwrap_or_else(|_| "bot".to_owned())
}

/// The aliases that find a bot in an "@" menu for this query, for FfiComposerRankCandidate.aliases.
#[uniffi::export]
pub fn bot_mention_aliases(query: String, name: String, bot_id: String) -> Vec<String> {
    catch_unwind(AssertUnwindSafe(|| {
        core::bot_mention_aliases(&query, &name, &bot_id)
    }))
    .unwrap_or_default()
}

/// The record of a bot named inside a message by a link to its own chat. A record whose link is not in the text is left
/// out on send, so an app can pass one for every bot it offers.
#[uniffi::export]
pub fn bot_chat_context_record(
    bot_id: String,
    name: String,
    chat_thread_id: String,
) -> FfiComposerContextRecordInput {
    core::bot_chat_context_record(&bot_id, &name, &chat_thread_id).into()
}

/// The record that sends a message to another bot than its chat's own. The host takes one per message.
#[uniffi::export]
pub fn bot_recipient_context_record(bot_id: String, name: String) -> FfiComposerContextRecordInput {
    core::bot_recipient_context_record(&bot_id, &name).into()
}
