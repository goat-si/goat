//! Bots. Host-owned, stored as `<dataDir>/bots/<botId>.json`; the main bot GOAT exists from
//! first start. Each bot owns one `bot` thread.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::GOAT_SKILL_NAME_PREFIX;
use crate::ids::{BotId, ThreadId};
use crate::model::ModelSelection;

#[path = "bot_chat_tabs.rs"]
mod chat_tabs_order;
pub use chat_tabs_order::{closed_at_order_key, parse_rfc3339_utc};

#[path = "bot_turn_economy.rs"]
mod turn_economy;
pub use turn_economy::*;

/// Personal resources available within a bot session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotSessionCapabilities {
    pub personal_memory: bool,
    pub history: bool,
    pub context_awareness: bool,
    pub personal_skills: bool,
    pub personal_vaults: bool,
    pub chats: bool,
}

impl BotSessionCapabilities {
    pub const PERSONAL_CAPABILITIES: Self = Self {
        personal_memory: true,
        history: true,
        context_awareness: true,
        personal_skills: true,
        personal_vaults: true,
        chats: true,
    };
    pub const NO_PERSONAL_CAPABILITIES: Self = Self {
        personal_memory: false,
        history: false,
        context_awareness: false,
        personal_skills: false,
        personal_vaults: false,
        chats: false,
    };
    /// Incognito sessions may chat but cannot access personal resources.
    pub const INCOGNITO_CAPABILITIES: Self = Self {
        chats: true,
        ..Self::NO_PERSONAL_CAPABILITIES
    };
    /// Onboarding may use context awareness and chat.
    pub const ONBOARDING_CAPABILITIES: Self = Self {
        context_awareness: true,
        chats: true,
        ..Self::NO_PERSONAL_CAPABILITIES
    };

    pub const fn intersect(self, other: Self) -> Self {
        Self {
            personal_memory: self.personal_memory && other.personal_memory,
            history: self.history && other.history,
            context_awareness: self.context_awareness && other.context_awareness,
            personal_skills: self.personal_skills && other.personal_skills,
            personal_vaults: self.personal_vaults && other.personal_vaults,
            chats: self.chats && other.chats,
        }
    }

    pub const fn is_subset_of(self, ceiling: Self) -> bool {
        (!self.personal_memory || ceiling.personal_memory)
            && (!self.history || ceiling.history)
            && (!self.context_awareness || ceiling.context_awareness)
            && (!self.personal_skills || ceiling.personal_skills)
            && (!self.personal_vaults || ceiling.personal_vaults)
            && (!self.chats || ceiling.chats)
    }

    pub fn escalated_bits(sender: Self, recipient: Self) -> Vec<&'static str> {
        [
            (
                "personalMemory",
                sender.personal_memory,
                recipient.personal_memory,
            ),
            ("history", sender.history, recipient.history),
            (
                "contextAwareness",
                sender.context_awareness,
                recipient.context_awareness,
            ),
            (
                "personalSkills",
                sender.personal_skills,
                recipient.personal_skills,
            ),
            (
                "personalVaults",
                sender.personal_vaults,
                recipient.personal_vaults,
            ),
            ("chats", sender.chats, recipient.chats),
        ]
        .into_iter()
        .filter_map(|(name, before, after)| (!before && after).then_some(name))
        .collect()
    }
}

/// Provenance determines the ceiling for access to personal resources.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BotTrustOrigin {
    #[default]
    LocalOwner,
    Organization,
    InstalledTemplate,
    SharedExternal,
    #[serde(other)]
    Unknown,
}

fn is_default_trust_origin(origin: &BotTrustOrigin) -> bool {
    *origin == BotTrustOrigin::LocalOwner
}

/// Validates a host-managed custom bot avatar path (`/api/bots/avatars/av_<32hex>.<ext>`).
pub fn is_valid_bot_avatar_path(path: &str) -> bool {
    let Some(filename) = path.strip_prefix("/api/bots/avatars/") else {
        return false;
    };
    is_valid_bot_avatar_filename(filename)
}

/// Validates the filename component of a host-managed custom bot avatar (`av_<32hex>.<ext>`).
pub fn is_valid_bot_avatar_filename(filename: &str) -> bool {
    let Some(rest) = filename.strip_prefix("av_") else {
        return false;
    };
    let Some((hex, ext)) = rest.split_once('.') else {
        return false;
    };
    hex.len() == 32
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && matches!(ext, "png" | "jpg" | "webp" | "gif")
}

/// Validates a custom bot avatar crop framing mode.
pub fn is_valid_bot_avatar_crop(crop: &str) -> bool {
    matches!(crop, "circle" | "rounded" | "square")
}

fn deserialize_bot_avatar_url<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(deserializer)?;
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if !is_valid_bot_avatar_path(trimmed) {
        return Err(serde::de::Error::custom(
            "imageUrl must be a host-managed /api/bots/avatars/av_<32hex>.<ext> path",
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

fn deserialize_bot_avatar_crop<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(deserializer)?;
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if !is_valid_bot_avatar_crop(trimmed) {
        return Err(serde::de::Error::custom(
            "imageCrop must be one of: circle, rounded, square",
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

/// A bot's face, drawn by `packages/bot-face` or a host-stored custom avatar image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotFace {
    pub shape: String,
    pub color: String,
    /// The GOAT mark instead of a generated face.
    pub goat: bool,
    /// Optional host-stored custom avatar image path (`/api/bots/avatars/av_<32hex>.<ext>`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_bot_avatar_url"
    )]
    #[ts(optional)]
    pub image_url: Option<String>,
    /// Optional crop framing for custom avatar images (`"circle" | "rounded" | "square"`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_bot_avatar_crop"
    )]
    #[ts(optional)]
    pub image_crop: Option<String>,
}

/// `main` is the GOAT bot; every other bot is a `member`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BotRole {
    Main,
    Member,
}

crate::open_enum! {
    /// Lifecycle of a bot proposal.
    pub enum BotProposalStatus {
        Pending => "pending",
        Accepted => "accepted",
        Dismissed => "dismissed",
        Expired => "expired",
    }
}

/// A proposed member bot awaiting a person's decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotProposal {
    pub proposal_id: String,
    pub name: String,
    pub face: BotFace,
    pub purpose: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::instructions"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(max = 16384))]
    pub instructions: Option<String>,
    #[serde(
        deserialize_with = "proposal_reason",
        serialize_with = "serialize_proposal_reason"
    )]
    #[schemars(length(min = 1, max = 1000))]
    pub reason: String,
    pub expires_at: String,
    pub status: BotProposalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_id: Option<BotId>,
}

fn proposal_reason<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 1000 {
        return Err(serde::de::Error::custom(
            "reason must contain 1 to 1000 characters",
        ));
    }
    Ok(value.to_owned())
}

fn serialize_proposal_reason<S: serde::Serializer>(
    value: &str,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 1000 {
        return Err(serde::ser::Error::custom(
            "reason must contain 1 to 1000 characters",
        ));
    }
    serializer.serialize_str(value)
}

/// The `"all"` of a [BotToolAllowlist].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BotToolsAll {
    All,
}

/// The names a [BotToolAllowlist::Except] keeps out: `{"except": ["name", ...]}` (B-14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BotToolDenyList {
    pub except: Vec<String>,
}

/// v1 `BotToolAllowlist` (`packages/contracts/src/botProfile.ts:34` @ 916b5ccc1b2): every tool of
/// a kind, or only the named ones (each a trimmed, non-empty name of at most 256 characters, at
/// most 256 names; the host checks both). GOAT 2 adds every one except the named ones
/// (`{"except": [...]}`, skills only; B-14), which neither of v1's shapes can be read as. A host
/// that keeps it says `botSkillsDenylist` in `host_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum BotToolAllowlist {
    All(BotToolsAll),
    Only(Vec<String>),
    Except(BotToolDenyList),
}

impl BotToolAllowlist {
    /// The names allowed, or None when the list is not a closed set (all, or all but some).
    pub fn names(&self) -> Option<&[String]> {
        match self {
            Self::All(_) | Self::Except(_) => None,
            Self::Only(names) => Some(names),
        }
    }

    /// Whether a tool named `name` is allowed.
    pub fn allows(&self, name: &str) -> bool {
        match self {
            Self::All(_) => true,
            Self::Only(names) => names.iter().any(|n| n == name),
            Self::Except(deny) => !deny.except.iter().any(|n| n == name),
        }
    }

    /// Whether every tool is allowed (`all`, or an empty except list).
    pub fn is_all(&self) -> bool {
        match self {
            Self::All(_) => true,
            Self::Only(_) => false,
            Self::Except(deny) => deny.except.is_empty(),
        }
    }

    /// Whether `self` takes away a tool `before` allowed (absent means all).
    fn narrows(&self, before: Option<&Self>) -> bool {
        if self.is_all() {
            return false;
        }
        let Some(before) = before.filter(|b| !b.is_all()) else {
            return true;
        };
        match (before, self) {
            (Self::Only(was), _) => was.iter().any(|name| !self.allows(name)),
            // An open set narrowed to a closed one always loses names.
            (Self::Except(_), Self::Only(_)) => true,
            (Self::Except(was), Self::Except(now)) => {
                now.except.iter().any(|name| !was.except.contains(name))
            }
            (Self::All(_), _) | (_, Self::All(_)) => unreachable!("handled by is_all"),
        }
    }

    /// [Self::narrows] for skills (B-14): a GOAT global skill is one skill under `<name>` and
    /// `goat:<name>`, so a list naming it either way is compared as that one skill. Whether
    /// `self` takes away a skill `before` allowed: for each skill a list names, the workspace skill
    /// of that name and the GOAT global of it; any other skill only by the lists' kinds.
    fn narrows_skills(&self, before: Option<&Self>) -> bool {
        if self.is_all() {
            return false;
        }
        let Some(before) = before.filter(|b| !b.is_all()) else {
            return true;
        };
        if matches!((before, self), (Self::Except(_), Self::Only(_))) {
            return true;
        }
        let names = |list: &Self| match list {
            Self::All(_) => Vec::new(),
            Self::Only(names) => names.clone(),
            Self::Except(deny) => deny.except.clone(),
        };
        let keeps = |list: &Self, spellings: &[String]| match list {
            Self::All(_) => true,
            Self::Only(names) => spellings.iter().any(|s| names.contains(s)),
            Self::Except(deny) => !spellings.iter().any(|s| deny.except.contains(s)),
        };
        let mut mentioned = names(before);
        mentioned.extend(names(self));
        mentioned.iter().any(|name| {
            let base = name.strip_prefix(GOAT_SKILL_NAME_PREFIX).unwrap_or(name);
            let goat = [base.to_owned(), format!("{GOAT_SKILL_NAME_PREFIX}{base}")];
            let workspace = [base.to_owned()];
            [&goat[..], &workspace[..]]
                .into_iter()
                .any(|skill| keeps(before, skill) && !keeps(self, skill))
        })
    }
}

/// v1 `BotTools` (`botProfile.ts:35-38`): which MCP servers and skills a bot may use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotTools {
    pub mcp_servers: BotToolAllowlist,
    pub skills: BotToolAllowlist,
}

impl BotTools {
    /// v1 `botToolsNarrowed` (`apps/server/src/channels/channelBotTools.ts:8-14` @ 916b5ccc1b2):
    /// whether `next` takes away a tool `previous` allowed. Absent tools mean all.
    pub fn narrowed(previous: Option<&BotTools>, next: Option<&BotTools>) -> bool {
        let servers = next.is_some_and(|n| n.mcp_servers.narrows(previous.map(|t| &t.mcp_servers)));
        servers || next.is_some_and(|n| n.skills.narrows_skills(previous.map(|t| &t.skills)))
    }
}

/// `bots/<botId>.json` and the `bot_changed` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotProfile {
    pub bot_id: BotId,
    pub name: String,
    pub purpose: String,
    pub face: BotFace,
    pub role: BotRole,
    /// The bot's own `bot` thread (v1 `sessionThreadId`).
    pub session_thread_id: ThreadId,
    /// v1 `defaultModelSelection`.
    pub default_model_selection: ModelSelection,
    /// v1 `BotInstructions`: at most 16384 characters, checked by serde and schema alike. v1's
    /// 16384 UTF-8 byte cap is enforced by the host's bot store, not by this contract.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::instructions"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(max = 16384))]
    pub instructions: Option<String>,
    /// RFC 3339 timestamp when this bot was archived; absent when active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub archived_at: Option<String>,
    /// When true, this bot is bidirectionally isolated from shared account memory
    /// (`USER.md`, global `MEMORY.md`, shared topic pages, and shared episodic extraction).
    #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub exclude_shared_memory: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub capabilities: Option<BotSessionCapabilities>,
    #[serde(default, skip_serializing_if = "is_default_trust_origin")]
    #[ts(optional, as = "Option<BotTrustOrigin>")]
    pub trust_origin: BotTrustOrigin,
    /// v1 `BotProfile.tools` (`botProfile.ts:46`): the MCP servers and skills this bot may use.
    /// Absent means all. GOAT 2 cannot apply a narrower list to an engine yet, so as in v1
    /// (`channelBotTools.ts:16-22`) a bot whose list is narrower than all does not run: its
    /// running work ends with `run.finished` `stoppedBy: "tools_changed"` and later starts are
    /// refused until its tools are all again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tools: Option<BotTools>,
    /// Per-connector access, account and tool bindings (`Off | ReadOnly | ReadWrite`). Absent
    /// inherits the default owner policy (D5 external-send and email guards still enforced).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub connectors: Option<crate::connector::BotConnectorBindings>,
    /// Pre-approved backup models (PRD v3 B1), tried in order when the bot's own model cannot
    /// run, on a host with the bot model policy on ([crate::BOT_MODEL_POLICY_CAPABILITY]). Empty
    /// (the default) = the bot never switches model by itself. An entry on another provider
    /// carries the person's consent ([crate::validate_approved_fallbacks]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<crate::ApprovedFallback>>")]
    pub approved_fallbacks: Vec<crate::model_policy::ApprovedFallback>,
    /// The runtime mode this bot's own `bot` thread runs with (Settings > Bots & Channels, the
    /// bot chat's runtime mode picker, `bot.update`). Absent = the host default
    /// (full-access, docs/DECISIONS.md). It controls only how the bot's tool calls are
    /// approved; it never widens the bot's capabilities, tools or memory isolation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub runtime_mode: Option<crate::RuntimeMode>,
    /// When true, this bot pauses once via `request.ask` before externally visible sends, posts,
    /// purchases, deletions, or final submits not yet confirmed. Default false (follow through).
    #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub final_confirm: bool,
    /// More chats of this bot (#4246): `bot` threads of the same bot beside
    /// [Self::session_thread_id], in tab order. Each shares the bot's identity, instructions,
    /// memory, tools and capabilities and has its own provider and model (its card's engine).
    /// The session thread is always the first tab and is never listed here. Absent (the
    /// default) = the bot has its one session thread only, as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<BotChatTab>>")]
    pub chat_tabs: Vec<BotChatTab>,
    /// The machine this bot starts its work on (#6216 Level 1): a machine node id, named in the
    /// bot's session brief with the tool fields that target it. Absent (the default, and in every
    /// profile written before it) = the bot's existing behavior. A stored id this build cannot
    /// use reads as absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::execution_machine::work_machine::serialize",
        deserialize_with = "crate::execution_machine::work_machine::deserialize_lenient"
    )]
    #[ts(optional)]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub default_work_machine_id: Option<String>,
    /// B-13 opt-in fast replies ([BotFastRoutingConfig]). Absent (the default, and in every
    /// profile written before it) = every reply runs on the bot's model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fast_routing: Option<BotFastRoutingConfig>,
    /// B-13 1-hour prompt-cache policy ([BotCachePolicyConfig]). Absent (the default) = off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cache_policy: Option<BotCachePolicyConfig>,
}

/// [BotProfile::chat_tabs]: one more chat of a bot. Closing keeps the thread (`closedAt` set);
/// reopening clears it, most recently closed first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotChatTab {
    pub thread_id: ThreadId,
    /// RFC 3339 time a person closed the tab; absent while it is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub closed_at: Option<String>,
}

impl BotProfile {
    /// Whether `thread` is one of this bot's chats: its session thread or a chat tab (open or
    /// closed).
    pub fn owns_chat(&self, thread: &ThreadId) -> bool {
        &self.session_thread_id == thread || self.chat_tabs.iter().any(|t| &t.thread_id == thread)
    }

    /// The open chats in tab order: the session thread first, then the open chat tabs.
    pub fn open_chats(&self) -> Vec<ThreadId> {
        std::iter::once(self.session_thread_id.clone())
            .chain(
                self.chat_tabs
                    .iter()
                    .filter(|t| t.closed_at.is_none())
                    .map(|t| t.thread_id.clone()),
            )
            .collect()
    }

    /// The chat tab to reopen when none is named: the most recently closed one (the later in
    /// tab order on a tie).
    pub fn last_closed_chat(&self) -> Option<&ThreadId> {
        self.chat_tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                t.closed_at
                    .as_deref()
                    .map(|at| (closed_at_order_key(at), i, &t.thread_id))
            })
            .max_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, _, id)| id)
    }
}

/// Maximum **open** chat tabs beside the session thread enforced by `bot_chat_tab` `Open` and
/// `Reopen` (#6599). Closed tabs are past-chat history and never count toward this open-tab limit;
/// bots that already exceed it (for example from earlier builds or 7-day delete-receipt recovery
/// via `restore_deleted_thread`) keep their open tabs intact until closed below the cap.
pub const BOT_CHAT_TABS_OPEN_MAX: usize = 32;

/// At most this many chat tabs per bot (open and closed combined), beside its session thread.
///
/// Headroom math:
/// - Each `BotChatTab` serializes to ~52 B open / ~92 B closed (~110 B worst-case).
/// - At 512 tabs, `chatTabs` adds ~55 KiB; even with maximal `BotProfile` instructions (16 KiB)
///   and metadata (~8 KiB), one `BotProfile` / `BotChanged` WS frame stays around ~80 KiB —
///   under 1% of [`crate::limits::HOST_FRAME_MAX_BYTES`] (8 MiB).
/// - In Fleet Hub archives (`auto_hub/archive.rs`), 512 per bot is 1/4 of `MAX_CHATS = 2048`
///   across the whole roster and well within `MAX_BYTES = 128 MiB`.
/// - `PoolReplicaProfile` (`pool_sync`) does not carry `chat_tabs`, and `phone_roster` strips
///   closed tabs before sending the roster to phones.
pub const BOT_CHAT_TABS_MAX: usize = 512;

/// `bot_chat_tab` (#4246): what to do with one of a bot's chat tabs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum BotChatTabAction {
    /// Start a new chat of the bot. `title` names the tab (else the bot's name);
    /// `modelSelection` picks its provider and model (else the bot's default model).
    Open {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(max = 200))]
        title: Option<String>,
        #[serde(
            default,
            rename = "modelSelection",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        model_selection: Option<crate::ModelSelection>,
    },
    /// Close a chat tab (its thread is kept). The session thread cannot be closed.
    Close {
        #[serde(rename = "threadId")]
        thread_id: ThreadId,
    },
    /// Reopen a closed chat tab: the one named, else the most recently closed.
    Reopen {
        #[serde(default, rename = "threadId", skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        thread_id: Option<ThreadId>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelBotNote {
    pub index: u32,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub date: Option<String>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replaces: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replaced_by: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelListBotNotesResult {
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub revision: Option<String>,
    pub notes: Vec<ChannelBotNote>,
    pub truncated: bool,
}

crate::open_enum! {
    /// [BotWorkRow::state]: where a bot's piece of work stands (PRD part7/multi-bot "screens").
    pub enum BotWorkState {
        /// Not started yet: a host of an earlier version keeps it behind its limit on the bot's lanes.
        Queued => "queued",
        Working => "working",
        /// The worker has an open question or approval for a person.
        WaitingForYou => "waiting_for_you",
        /// The worker's provider hit a usage limit; it waits for the limit to reset.
        WaitingReset => "waiting_reset",
        /// No progress for the stall threshold (20 minutes) and not waited on.
        NoProgress => "no_progress",
        /// The worker's run ended.
        Done => "done",
    }
}

/// [BotWorkRow::deliverables]: how many of the work's deliverables are done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotWorkDeliverables {
    pub done: u32,
    pub total: u32,
}

/// One piece of a bot's delegated work, from the host's work ledger (`bot_work_changed`,
/// `list_bot_work`): the rows of the bot's Work list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotWorkRow {
    /// The ledger's key for the work (normalized title).
    pub work_key: String,
    /// The worker thread; absent while the work is queued or its worker is being made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
    pub title: String,
    pub state: BotWorkState,
    /// RFC 3339: when the row entered `state` (for `no_progress`, the last activity).
    pub since: String,
    /// The machine the work runs on (its name), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine: Option<String>,
    /// `waiting_reset`: when the provider's limit resets and the work resumes, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resume_at: Option<String>,
    /// Deliverables done of total, when the work names them (not produced yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deliverables: Option<BotWorkDeliverables>,
}

/// The remote main bot and its machine (`host_status.poolMain`). Auto fleets resolve
/// its physical ID from the applied roster. Omitted on the machine holding the main.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolMainBot {
    /// The bot's id on its own machine.
    pub bot_id: BotId,
    /// The machine that holds it (`MachineRef.nodeId`).
    #[serde(
        deserialize_with = "crate::machine::read_id",
        serialize_with = "crate::machine::write_id"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: String,
}

impl PoolMainBot {
    /// None when either id could not be sent (an empty bot id or a node id `MachineRef` refuses).
    pub fn new(bot_id: &str, node_id: &str) -> Option<Self> {
        (!bot_id.trim().is_empty() && crate::machine::valid_id(node_id)).then(|| Self {
            bot_id: BotId::new(bot_id),
            node_id: node_id.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ProviderInstanceId;

    fn tools(mcp: serde_json::Value, skills: serde_json::Value) -> BotTools {
        serde_json::from_value(serde_json::json!({ "mcpServers": mcp, "skills": skills }))
            .expect("v1 BotTools shape")
    }

    #[test]
    fn bot_tools_wire_shape_is_v1s_all_or_names() {
        let t = tools(serde_json::json!("all"), serde_json::json!(["review"]));
        assert_eq!(t.mcp_servers, BotToolAllowlist::All(BotToolsAll::All));
        assert_eq!(t.skills, BotToolAllowlist::Only(vec!["review".into()]));
        assert_eq!(
            serde_json::to_value(&t).unwrap(),
            serde_json::json!({ "mcpServers": "all", "skills": ["review"] })
        );
        assert!(
            serde_json::from_value::<BotTools>(
                serde_json::json!({ "mcpServers": "some", "skills": "all" })
            )
            .is_err(),
            "only the literal all or a list"
        );
    }

    /// v1 `botToolsNarrowed` (`channelBotTools.ts:8-14` @ 916b5ccc1b2), case by case.
    #[test]
    fn bot_tools_narrowed_matches_v1() {
        let all = tools(serde_json::json!("all"), serde_json::json!("all"));
        let ab = tools(serde_json::json!(["a", "b"]), serde_json::json!("all"));
        let a = tools(serde_json::json!(["a"]), serde_json::json!("all"));
        let abc = tools(serde_json::json!(["a", "b", "c"]), serde_json::json!("all"));
        let skills_none = tools(serde_json::json!("all"), serde_json::json!([]));
        // Absent means all, both before and after.
        assert!(!BotTools::narrowed(None, None));
        assert!(!BotTools::narrowed(None, Some(&all)));
        assert!(!BotTools::narrowed(Some(&ab), None), "widening to all");
        assert!(
            !BotTools::narrowed(Some(&ab), Some(&all)),
            "widening to all"
        );
        assert!(BotTools::narrowed(None, Some(&ab)), "all -> a list");
        assert!(BotTools::narrowed(Some(&all), Some(&skills_none)));
        assert!(BotTools::narrowed(Some(&ab), Some(&a)), "b taken away");
        assert!(!BotTools::narrowed(Some(&ab), Some(&abc)), "only added");
        assert!(!BotTools::narrowed(Some(&ab), Some(&ab)), "unchanged");
        // v1 botToolsRefusal: a bot runs only while its tools are not narrower than all.
        assert!(BotTools::narrowed(None, Some(&abc)));
    }

    /// B-14: `{"except": [...]}` reads as its own shape and narrows as the names it keeps out.
    #[test]
    fn bot_tools_except_list_reads_unambiguously_and_narrows_by_what_it_keeps_out() {
        let deny = |names: &[&str]| {
            tools(
                serde_json::json!("all"),
                serde_json::json!({ "except": names }),
            )
        };
        let except_a = deny(&["a"]);
        assert_eq!(
            except_a.skills,
            BotToolAllowlist::Except(BotToolDenyList {
                except: vec!["a".into()]
            })
        );
        assert_eq!(
            serde_json::to_value(&except_a).unwrap(),
            serde_json::json!({ "mcpServers": "all", "skills": { "except": ["a"] } })
        );
        assert!(except_a.skills.allows("b") && !except_a.skills.allows("a"));
        assert!(
            serde_json::from_value::<BotTools>(
                serde_json::json!({ "mcpServers": "all", "skills": { "except": ["a"], "x": 1 } })
            )
            .is_err(),
            "no other keys"
        );
        let all = tools(serde_json::json!("all"), serde_json::json!("all"));
        let only_ab = tools(serde_json::json!("all"), serde_json::json!(["a", "b"]));
        let only_b = tools(serde_json::json!("all"), serde_json::json!(["b"]));
        let except_ab = deny(&["a", "b"]);
        let except_none = deny(&[]);
        assert!(BotTools::narrowed(Some(&all), Some(&except_a)));
        assert!(BotTools::narrowed(None, Some(&except_a)));
        assert!(
            !BotTools::narrowed(Some(&all), Some(&except_none)),
            "nothing kept out"
        );
        assert!(!BotTools::narrowed(Some(&except_a), Some(&all)), "widening");
        assert!(
            BotTools::narrowed(Some(&except_a), Some(&except_ab)),
            "b kept out"
        );
        assert!(
            !BotTools::narrowed(Some(&except_ab), Some(&except_a)),
            "b let back"
        );
        assert!(
            BotTools::narrowed(Some(&except_a), Some(&only_b)),
            "open to closed"
        );
        assert!(
            BotTools::narrowed(Some(&only_ab), Some(&except_a)),
            "a taken away"
        );
        assert!(
            !BotTools::narrowed(Some(&only_b), Some(&except_a)),
            "b still allowed"
        );
    }

    /// B-14 review round 4: a GOAT global skill is one skill under `report` and `goat:report`, so
    /// a change that keeps it out under the other spelling still narrows (and a sender denied it
    /// counts as narrower than a recipient allowed it). Unchanged lists and other names do not.
    #[test]
    fn bot_skills_narrow_across_both_spellings_of_a_goat_skill() {
        let skills = |v: serde_json::Value| tools(serde_json::json!("all"), v);
        let only = |n: &str| skills(serde_json::json!([n]));
        let except = |n: &str| skills(serde_json::json!({ "except": [n] }));
        for (a, b) in [("goat:report", "report"), ("report", "goat:report")] {
            assert!(
                BotTools::narrowed(Some(&only(a)), Some(&except(b))),
                "{a} -> except {b}"
            );
            assert!(
                !BotTools::narrowed(Some(&only(a)), Some(&only(a))),
                "unchanged {a}"
            );
            assert!(
                !BotTools::narrowed(Some(&except(a)), Some(&except(a))),
                "unchanged {a}"
            );
        }
        // `except report` keeps out the GOAT skill and a workspace `report`; `except goat:report`
        // only the GOAT one.
        assert!(BotTools::narrowed(
            Some(&except("goat:report")),
            Some(&except("report"))
        ));
        assert!(!BotTools::narrowed(
            Some(&except("report")),
            Some(&except("goat:report"))
        ));
        assert!(!BotTools::narrowed(
            Some(&only("goat:report")),
            Some(&only("report"))
        ));
        assert!(!BotTools::narrowed(
            Some(&only("x")),
            Some(&except("goat:report"))
        ));
        assert!(!BotTools::narrowed(Some(&except("x")), Some(&except("x"))));
        // MCP servers keep exact names.
        let servers = |v: serde_json::Value| tools(v, serde_json::json!("all"));
        assert!(!BotTools::narrowed(
            Some(&servers(serde_json::json!(["goat:a"]))),
            Some(&servers(serde_json::json!(["goat:a", "a"])))
        ));
    }

    #[test]
    fn proposal_roundtrips_and_checks_reason_and_instructions() {
        let input = serde_json::json!({
            "proposalId": "proposal-1", "name": "Ops", "purpose": "Deploys",
            "face": { "shape": "round", "color": "#224466", "goat": false },
            "reason": "  help deploy  ", "expiresAt": "2026-12-12T00:00:00Z",
            "status": "pending", "instructions": "Be careful"
        });
        let proposal: BotProposal = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(proposal.reason, "help deploy");
        let encoded = serde_json::to_value(&proposal).unwrap();
        assert_eq!(
            serde_json::from_value::<BotProposal>(encoded).unwrap(),
            proposal
        );
        let mut invalid = input.clone();
        invalid["reason"] = "   ".into();
        assert!(serde_json::from_value::<BotProposal>(invalid).is_err());
        let mut invalid = proposal;
        invalid.reason = " ".into();
        assert!(serde_json::to_value(invalid).is_err());
        let mut invalid = input;
        invalid["instructions"] = "x".repeat(16385).into();
        assert!(serde_json::from_value::<BotProposal>(invalid).is_err());
    }

    #[test]
    fn bot_profile_exclude_shared_memory_defaults_false_omits_when_false_and_roundtrips_true() {
        let legacy_json = serde_json::json!({
            "botId": "bot-1",
            "name": "Ops",
            "purpose": "Deploys",
            "face": { "shape": "round", "color": "#224466", "goat": false },
            "role": "member",
            "sessionThreadId": "thr-1",
            "defaultModelSelection": { "instanceId": "codex", "model": "gpt-5" }
        });
        let decoded: BotProfile = serde_json::from_value(legacy_json.clone()).unwrap();
        assert!(!decoded.exclude_shared_memory);
        let reencoded = serde_json::to_value(&decoded).unwrap();
        assert_eq!(reencoded, legacy_json);
        assert!(reencoded.get("excludeSharedMemory").is_none());

        let isolated = BotProfile {
            default_work_machine_id: None,
            fast_routing: None,
            cache_policy: None,
            runtime_mode: None,
            bot_id: BotId::new("bot-iso"),
            name: "Isolated".into(),
            purpose: "Private".into(),
            face: BotFace {
                shape: "square".into(),
                color: "#112233".into(),
                goat: false,
                image_url: None,
                image_crop: None,
            },
            role: BotRole::Member,
            session_thread_id: ThreadId::new("thr-iso"),
            default_model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            },
            instructions: None,
            archived_at: None,
            exclude_shared_memory: true,
            capabilities: None,
            trust_origin: Default::default(),
            tools: None,
            connectors: None,
            approved_fallbacks: Vec::new(),
            final_confirm: true,
            chat_tabs: Vec::new(),
        };
        let encoded = serde_json::to_value(&isolated).unwrap();
        assert_eq!(encoded["excludeSharedMemory"], serde_json::json!(true));
        assert_eq!(encoded["finalConfirm"], serde_json::json!(true));
        let roundtripped: BotProfile = serde_json::from_value(encoded).unwrap();
        assert_eq!(roundtripped, isolated);
    }
}
