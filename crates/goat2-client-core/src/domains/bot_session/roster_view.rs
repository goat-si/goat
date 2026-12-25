//! The roster and shared rooms as a native client asks [BotSessionStore] for them: the store's bots and cards, joined
//! with the choices the device keeps (pins, hidden bots, the chat on screen).

use serde::{Deserialize, Serialize};

use super::projections::normalize_raw_thread_id;
use super::rooms::{
    BotRoomBoard, BotRoomBot, BotRoomProjection, BotRoomThread, BotRoomsInput, project_bot_rooms,
};
use super::roster::{ALL_ENVIRONMENTS_SCOPE, normalize_scope_key};
use super::roster_layout::{
    BotActivity, BotRosterLayoutInput, BotRosterRow, BotRosterSections, BotRosterStyle,
    change_phone_pins, layout_bot_roster,
};
use super::store::BotSessionStore;
use super::types::{BOT_SESSION_SCHEMA_VERSION, BotRosterSnapshot, ThreadCardSummary};

/// A chat the person is looking at. Its unread marks are not counted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotOnScreenThread {
    pub environment_id: String,
    pub thread_id: String,
}

/// What a client passes for one roster read. Everything but the scope is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRosterViewRequest {
    /// `__all__` (or empty) or one environment id.
    #[serde(default)]
    pub scope_key: String,
    #[serde(default)]
    pub style: BotRosterStyle,
    #[serde(default)]
    pub pinned_keys: Option<Vec<String>>,
    #[serde(default)]
    pub hidden_keys: Vec<String>,
    #[serde(default)]
    pub show_all: bool,
    #[serde(default)]
    pub pinned_limit: Option<i32>,
    #[serde(default)]
    pub on_screen: Option<BotOnScreenThread>,
}

/// The whole Bots tab: rows, sections and badge totals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRosterView {
    pub schema_version: i32,
    pub roster: BotRosterSnapshot,
    pub sections: BotRosterSections,
    pub has_working_bot: bool,
    /// Bots that need the person, hidden ones left out.
    pub needs_you_count: i32,
    /// Unread marks of every bot, hidden ones left out.
    pub unread_count: i32,
}

/// The pins to save after the person pins or unpins a bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotPinChange {
    pub schema_version: i32,
    /// `false`: nothing to save.
    pub changed: bool,
    pub pinned_keys: Vec<String>,
}

/// What a client passes to list shared rooms. Bots and cards come from the store.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomsRequest {
    /// `__all__` (or empty) or the environment that keeps the boards.
    #[serde(default)]
    pub scope_key: String,
    pub boards: Vec<BotRoomBoard>,
    #[serde(default)]
    pub pinned_keys: Vec<String>,
    #[serde(default)]
    pub max_faces: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomsSnapshot {
    pub schema_version: i32,
    pub scope_key: String,
    pub rooms: Vec<BotRoomProjection>,
}

impl BotSessionStore {
    /// The roster with its sections and badge totals.
    pub fn project_roster_view(
        &self,
        request: &BotRosterViewRequest,
        now_ms: i64,
    ) -> BotRosterView {
        let mut roster = self.project_roster(&request.scope_key, now_ms);
        if let Some(open) = &request.on_screen {
            let thread_id = normalize_raw_thread_id(&open.thread_id);
            let environment_id = open.environment_id.trim();
            let seen = self
                .env_states
                .get(environment_id)
                .and_then(|state| state.cards.get(&thread_id))
                .filter(|card| !card.is_archived)
                .map_or(0, |card| card.unread_count);
            for entry in &mut roster.entries {
                if entry.environment_id == environment_id
                    && !entry.from_cache
                    && self
                        .open_thread_ids(environment_id, &entry.bot_id)
                        .contains(&thread_id)
                {
                    entry.unread_count = entry.unread_count.saturating_sub(seen);
                }
            }
        }
        let sections = layout_bot_roster(&layout_input(&roster, request));
        let shown = || {
            roster
                .entries
                .iter()
                .filter(|entry| !sections.hidden_keys.contains(&entry.key))
        };
        let needs_you = shown().filter(|entry| entry.activity == BotActivity::NeedsYou);
        BotRosterView {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            has_working_bot: shown().any(|entry| entry.activity == BotActivity::Working),
            needs_you_count: super::roster_layout::count(needs_you.count()),
            unread_count: shown().fold(0, |sum, entry| sum.saturating_add(entry.unread_count)),
            sections,
            roster,
        }
    }

    /// The pins to save when a phone pins (`pinned`) or unpins the bot with this roster key.
    pub fn change_roster_pin(
        &self,
        request: &BotRosterViewRequest,
        key: &str,
        pinned: bool,
        now_ms: i64,
    ) -> BotPinChange {
        let roster = self.project_roster(&request.scope_key, now_ms);
        let saved = change_phone_pins(&layout_input(&roster, request), key, pinned);
        BotPinChange {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            changed: saved.is_some(),
            pinned_keys: saved
                .or_else(|| request.pinned_keys.clone())
                .unwrap_or_default(),
        }
    }

    /// Lists the boards two or more of the store's bots share.
    pub fn list_bot_rooms(&self, request: &BotRoomsRequest, now_ms: i64) -> BotRoomsSnapshot {
        let scope_key = normalize_scope_key(&request.scope_key);
        let boards = request
            .boards
            .iter()
            .filter(|board| {
                scope_key == ALL_ENVIRONMENTS_SCOPE || board.environment_id.trim() == scope_key
            })
            .map(normalize_board)
            .collect();
        // A room can hold bots of machines outside the scope, so every known bot is a candidate.
        let bots = self
            .project_roster(ALL_ENVIRONMENTS_SCOPE, now_ms)
            .entries
            .into_iter()
            .map(|entry| BotRoomBot {
                thread_ids: self.all_thread_ids(&entry.environment_id, &entry.bot_id),
                environment_id: entry.environment_id,
                machine_label: entry.machine_label,
                bot_id: entry.bot_id,
                name: entry.name,
                is_main: entry.is_main,
                is_online: entry.is_online,
                face: entry.face,
            })
            .collect();
        let threads = self
            .env_states
            .iter()
            .flat_map(|(environment_id, state)| {
                state.cards.values().map(|card| BotRoomThread {
                    environment_id: environment_id.clone(),
                    thread_id: card.thread_id.clone(),
                    bot_id: card.bot_id.clone(),
                    activity: card_activity(card),
                    unread_count: if card.is_archived {
                        0
                    } else {
                        card.unread_count
                    },
                })
            })
            .collect();
        BotRoomsSnapshot {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            scope_key,
            rooms: project_bot_rooms(&BotRoomsInput {
                boards,
                bots,
                threads,
                pinned_keys: request.pinned_keys.clone(),
                max_faces: request.max_faces,
            }),
        }
    }

    /// The bot's session thread and its open chat tabs.
    fn open_thread_ids(&self, environment_id: &str, bot_id: &str) -> Vec<String> {
        self.resolve_profile(environment_id, bot_id)
            .map(|profile| profile.open_thread_ids().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// Every thread of the bot, closed chat tabs too.
    fn all_thread_ids(&self, environment_id: &str, bot_id: &str) -> Vec<String> {
        let Some(profile) = self.resolve_profile(environment_id, bot_id) else {
            return Vec::new();
        };
        let tabs = profile.chat_tabs.into_iter().map(|tab| tab.thread_id);
        std::iter::once(profile.session_thread_id)
            .chain(tabs)
            .filter(|thread_id| !thread_id.is_empty())
            .collect()
    }
}

fn layout_input(
    roster: &BotRosterSnapshot,
    request: &BotRosterViewRequest,
) -> BotRosterLayoutInput {
    BotRosterLayoutInput {
        style: request.style,
        rows: roster
            .entries
            .iter()
            .map(|entry| BotRosterRow {
                key: entry.key.clone(),
                is_main: entry.is_main,
                last_activity_at_ms: entry.last_activity_at_ms,
            })
            .collect(),
        pinned_keys: request.pinned_keys.clone(),
        hidden_keys: request.hidden_keys.clone(),
        show_all: request.show_all,
        pinned_limit: request.pinned_limit,
    }
}

fn card_activity(card: &ThreadCardSummary) -> BotActivity {
    match card {
        card if card.is_archived => BotActivity::Idle,
        card if card.needs_attention => BotActivity::NeedsYou,
        card if card.is_running => BotActivity::Working,
        _ => BotActivity::Idle,
    }
}

/// Native clients scope thread ids as `<environment>::<thread>`. The scope names the member's machine.
fn normalize_board(board: &BotRoomBoard) -> BotRoomBoard {
    let mut board = board.clone();
    board.environment_id = board.environment_id.trim().to_owned();
    board.board_id = board.board_id.trim().to_owned();
    board.owner_thread_id = board
        .owner_thread_id
        .map(|thread_id| normalize_raw_thread_id(&thread_id));
    for member in &mut board.members {
        if member.environment_id.is_none()
            && let Some((environment_id, _)) = member.thread_key.trim().rsplit_once("::")
        {
            member.environment_id = Some(environment_id.to_owned());
        }
        member.thread_key = normalize_raw_thread_id(&member.thread_key);
    }
    board
}
