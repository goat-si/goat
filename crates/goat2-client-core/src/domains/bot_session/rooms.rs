//! Shared rooms: thread boards that two or more different bots take part in.
//!
//! Hosts have no room of their own. A client passes the boards it already reads (`BoardSummary` and `BoardMembership`),
//! and a member's thread names its bot. A board whose members all belong to one bot is that bot's own work, not a room.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::projections::parse_rfc3339_utc;
use super::roster_layout::{BotActivity, count};
use super::types::BotFaceSummary;
use crate::indexes::js_trim;
use crate::mobile_ui_contracts::{ResolvedBotColor, resolve_bot_color};

/// Faces a room row overlaps when the client does not say.
pub const BOT_ROOM_DEFAULT_FACES: usize = 3;
/// Most faces one room row overlaps.
pub const BOT_ROOM_MAX_FACES: usize = 8;

/// A bot that can take part in a room, with the threads it answers in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomBot {
    pub environment_id: String,
    #[serde(default)]
    pub machine_label: String,
    pub bot_id: String,
    pub name: String,
    #[serde(default)]
    pub is_main: bool,
    #[serde(default)]
    pub is_online: bool,
    #[serde(default)]
    pub face: BotFaceSummary,
    #[serde(default)]
    pub thread_ids: Vec<String>,
}

/// A thread card, for the bot that owns the thread and what the thread is doing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomThread {
    pub environment_id: String,
    pub thread_id: String,
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub activity: BotActivity,
    #[serde(default)]
    pub unread_count: i32,
}

/// The fields of a wire `BoardMembership` a room needs. Other fields are ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomMember {
    pub thread_key: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub joined_at_seq: i64,
    /// The name of the machine the thread runs on. The host sends it for its own members too.
    #[serde(default)]
    pub host_name: Option<String>,
    /// The member's machine, when the client knows it. Not on the wire.
    #[serde(default)]
    pub environment_id: Option<String>,
}

/// The fields of a wire `BoardSummary` a room needs, with the board's members and what the client knows about it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomBoard {
    /// The machine that keeps the board.
    pub environment_id: String,
    pub board_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub owner_thread_id: Option<String>,
    #[serde(default)]
    pub high_water: i64,
    /// The last event the person has seen on this device. Without it, a room counts its threads' unread marks.
    #[serde(default)]
    pub read_seq: Option<i64>,
    #[serde(default)]
    pub last_event_at: Option<String>,
    #[serde(default)]
    pub tombstoned: bool,
    #[serde(default)]
    pub members: Vec<BotRoomMember>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomsInput {
    pub boards: Vec<BotRoomBoard>,
    #[serde(default)]
    pub bots: Vec<BotRoomBot>,
    #[serde(default)]
    pub threads: Vec<BotRoomThread>,
    /// Pinned rooms by [BotRoomProjection::key], in the person's order.
    #[serde(default)]
    pub pinned_keys: Vec<String>,
    #[serde(default)]
    pub max_faces: Option<i32>,
}

/// How many of the machines behind a list are online, for an `n/n` line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMachineSummary {
    pub online: i32,
    pub total: i32,
}

/// One bot of a room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomFace {
    pub environment_id: String,
    pub bot_id: String,
    pub name: String,
    pub is_main: bool,
    pub face: BotFaceSummary,
    pub color: ResolvedBotColor,
    /// What the bot is doing in this room, not elsewhere.
    pub activity: BotActivity,
}

/// A shared room as a list row shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomProjection {
    /// `<environmentId>::<boardId>`, the id room pins are saved under.
    pub key: String,
    pub environment_id: String,
    pub board_id: String,
    pub owner_thread_id: Option<String>,
    /// The board's title, else the names of the shown bots.
    pub title: String,
    /// The faces to overlap, the front one first.
    pub faces: Vec<BotRoomFace>,
    /// Bots behind the `+n` after the faces.
    pub overflow_count: i32,
    /// Every bot by name in face order, for a spoken label.
    pub bot_names: Vec<String>,
    pub activity: BotActivity,
    pub unread_count: i32,
    pub is_pinned: bool,
    pub last_event_at_ms: Option<i64>,
    pub machines: BotMachineSummary,
}

struct Seat {
    is_owner: bool,
    joined_at_seq: i64,
    activity: BotActivity,
}

/// Bots and cards by thread, so each member is one lookup.
struct Directory<'a> {
    bots: &'a [BotRoomBot],
    /// thread id -> (environment, index of the bot)
    owners: BTreeMap<&'a str, BTreeMap<&'a str, usize>>,
    threads: BTreeMap<(&'a str, &'a str), &'a BotRoomThread>,
}

impl<'a> Directory<'a> {
    fn new(input: &'a BotRoomsInput) -> Self {
        let mut owners: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
        let mut by_id: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for (index, bot) in input.bots.iter().enumerate() {
            by_id
                .entry((&bot.environment_id, &bot.bot_id))
                .or_insert(index);
            for thread_id in &bot.thread_ids {
                let machines = owners.entry(thread_id).or_default();
                machines.entry(&bot.environment_id).or_insert(index);
            }
        }
        let mut threads = BTreeMap::new();
        for card in &input.threads {
            let machine = card.environment_id.as_str();
            if let Some(index) = card
                .bot_id
                .as_deref()
                .and_then(|id| by_id.get(&(machine, id)))
            {
                let machines = owners.entry(&card.thread_id).or_default();
                machines.entry(machine).or_insert(*index);
            }
            threads
                .entry((machine, card.thread_id.as_str()))
                .or_insert(card);
        }
        Self {
            bots: &input.bots,
            owners,
            threads,
        }
    }

    /// The bot a member speaks for. A thread that moved with its bot can exist on two machines, so the machine decides:
    /// the one the client names, else the one whose label is the member's hostName, else the board's own. The host
    /// fills hostName for its own members too, so a name alone does not mean another machine.
    fn bot_of(&self, board: &BotRoomBoard, member: &BotRoomMember) -> Option<usize> {
        let machines = self.owners.get(member.thread_key.as_str())?;
        if let Some(machine) = member.environment_id.as_deref().filter(|id| !id.is_empty()) {
            return machines.get(machine).copied();
        }
        let home = machines.get(board.environment_id.as_str()).copied();
        let Some(host_name) = member
            .host_name
            .as_deref()
            .map(js_trim)
            .filter(|n| !n.is_empty())
        else {
            return home;
        };
        let mut labeled = machines.values().copied().filter(|index| {
            self.bots
                .get(*index)
                .is_some_and(|bot| js_trim(&bot.machine_label).eq_ignore_ascii_case(host_name))
        });
        match (labeled.next(), labeled.next()) {
            (Some(index), None) => Some(index),
            _ => home.or_else(|| {
                (machines.len() == 1)
                    .then(|| machines.values().next().copied())
                    .flatten()
            }),
        }
    }
}

/// Lists the shared rooms: pinned ones first in the person's order, then rooms that need the person, then the newest.
pub fn project_bot_rooms(input: &BotRoomsInput) -> Vec<BotRoomProjection> {
    let directory = Directory::new(input);
    let max_faces = input.max_faces.map_or(BOT_ROOM_DEFAULT_FACES, |wanted| {
        usize::try_from(wanted)
            .unwrap_or(0)
            .clamp(1, BOT_ROOM_MAX_FACES)
    });
    let mut seen = BTreeSet::new();
    let mut rooms: Vec<BotRoomProjection> = input
        .boards
        .iter()
        .filter(|board| !board.tombstoned && !board.board_id.is_empty())
        .filter(|board| seen.insert((board.environment_id.as_str(), board.board_id.as_str())))
        .filter_map(|board| project_room(&directory, board, max_faces))
        .collect();
    let place =
        |room: &BotRoomProjection| input.pinned_keys.iter().position(|key| *key == room.key);
    for room in &mut rooms {
        room.is_pinned = place(room).is_some();
    }
    rooms.sort_by_cached_key(|room| {
        (
            place(room).unwrap_or(usize::MAX),
            room.activity != BotActivity::NeedsYou,
            Reverse(room.last_event_at_ms),
            room.key.clone(),
        )
    });
    rooms
}

fn project_room(
    directory: &Directory<'_>,
    board: &BotRoomBoard,
    max_faces: usize,
) -> Option<BotRoomProjection> {
    let mut seats: BTreeMap<usize, Seat> = BTreeMap::new();
    let mut counted = BTreeSet::new();
    let mut thread_unread = 0i32;
    for member in board.members.iter().filter(|member| member.active) {
        let Some(index) = directory.bot_of(board, member) else {
            continue;
        };
        let machine = directory.bots.get(index)?.environment_id.as_str();
        let thread = (machine, member.thread_key.as_str());
        let card = directory.threads.get(&thread);
        if counted.insert(thread) {
            let unread = card.map_or(0, |card| card.unread_count.max(0));
            thread_unread = thread_unread.saturating_add(unread);
        }
        let is_owner = member.origin == "owner"
            || board.owner_thread_id.as_deref() == Some(member.thread_key.as_str());
        let activity = card.map(|card| card.activity).unwrap_or_default();
        let seat = seats.entry(index).or_insert(Seat {
            is_owner,
            joined_at_seq: member.joined_at_seq,
            activity,
        });
        seat.is_owner |= is_owner;
        seat.joined_at_seq = seat.joined_at_seq.min(member.joined_at_seq);
        seat.activity = seat.activity.max(activity);
    }
    if seats.len() < 2 {
        return None;
    }

    let mut seated: Vec<(&BotRoomBot, Seat)> = seats
        .into_iter()
        .filter_map(|(index, seat)| Some((directory.bots.get(index)?, seat)))
        .collect();
    seated.sort_by(|(a, a_seat), (b, b_seat)| {
        (
            !a_seat.is_owner,
            a_seat.joined_at_seq,
            &a.environment_id,
            &a.bot_id,
        )
            .cmp(&(
                !b_seat.is_owner,
                b_seat.joined_at_seq,
                &b.environment_id,
                &b.bot_id,
            ))
    });

    let mut machines: BTreeMap<&str, bool> = BTreeMap::new();
    for (bot, _) in &seated {
        *machines.entry(&bot.environment_id).or_default() |= bot.is_online;
    }
    let faces: Vec<BotRoomFace> = seated
        .iter()
        .map(|(bot, seat)| BotRoomFace {
            environment_id: bot.environment_id.clone(),
            bot_id: bot.bot_id.clone(),
            name: bot.name.clone(),
            is_main: bot.is_main,
            color: resolve_bot_color(bot.face.color.as_deref().unwrap_or_default()),
            face: bot.face.clone(),
            activity: if bot.is_online {
                seat.activity
            } else {
                BotActivity::Offline
            },
        })
        .collect();
    let activity = faces.iter().map(|face| face.activity).max()?;
    let bot_names: Vec<String> = faces.iter().map(|face| face.name.clone()).collect();
    let mut shown = faces;
    shown.truncate(max_faces);
    let title = board
        .title
        .as_deref()
        .map(js_trim)
        .filter(|title| !title.is_empty())
        .map_or_else(
            || bot_names[..shown.len()].join(", "),
            std::borrow::ToOwned::to_owned,
        );
    Some(BotRoomProjection {
        key: format!("{}::{}", board.environment_id, board.board_id),
        environment_id: board.environment_id.clone(),
        board_id: board.board_id.clone(),
        owner_thread_id: board.owner_thread_id.clone(),
        title,
        overflow_count: count(bot_names.len() - shown.len()),
        faces: shown,
        bot_names,
        activity,
        unread_count: board.read_seq.map_or(thread_unread, |read| {
            i32::try_from(board.high_water.saturating_sub(read).max(0)).unwrap_or(i32::MAX)
        }),
        is_pinned: false,
        last_event_at_ms: board.last_event_at.as_deref().and_then(epoch_ms),
        machines: BotMachineSummary {
            online: count(machines.values().filter(|online| **online).count()),
            total: count(machines.len()),
        },
    })
}

fn epoch_ms(text: &str) -> Option<i64> {
    let (seconds, nanos) = parse_rfc3339_utc(text)?;
    Some(
        seconds
            .saturating_mul(1_000)
            .saturating_add(i64::from(nanos / 1_000_000)),
    )
}
