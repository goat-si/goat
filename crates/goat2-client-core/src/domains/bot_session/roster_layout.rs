// Parity-Pair: packages/goat2-client/src/botRoster.ts
//! Which bots a roster shows pinned, listed, folded and hidden.
//!
//! The phone and the desktop sidebar lay the same bots out differently on purpose. Both layouts are rules of this file,
//! so a client passes its rows and choices and draws the answer.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Most bots a phone shows pinned, the main bot included.
pub const PHONE_MAX_PINNED: usize = 6;
/// Bots a phone pins before the person chose any.
pub const PHONE_DEFAULT_PINNED: usize = 3;
/// Unpinned bots a phone lists before Show all.
pub const PHONE_COLLAPSED_UNPINNED: usize = 6;

/// What a bot is doing, as its row, tile or room face shows it. Ordered from quiet to urgent.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum BotActivity {
    /// Its machine is offline.
    Offline,
    #[default]
    Idle,
    Working,
    NeedsYou,
}

/// Which surface lays the roster out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotRosterStyle {
    /// The main bot is always pinned. Pinned bots keep roster order.
    #[default]
    Phone,
    /// Only the person's pins, in the person's order. The main bot leads the rest.
    Desktop,
}

/// One bot of the roster, in roster order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRosterRow {
    /// The id pins and hidden bots are saved under.
    pub key: String,
    #[serde(default)]
    pub is_main: bool,
    /// When the bot last had a message or a run. Unpinned bots are listed newest first, those without a time last.
    #[serde(default)]
    pub last_activity_at_ms: Option<i64>,
}

/// The rows of a roster and what the person chose for them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRosterLayoutInput {
    #[serde(default)]
    pub style: BotRosterStyle,
    pub rows: Vec<BotRosterRow>,
    /// `None` before the person chose. An empty list is a choice.
    #[serde(default)]
    pub pinned_keys: Option<Vec<String>>,
    #[serde(default)]
    pub hidden_keys: Vec<String>,
    /// Phone: list every unpinned bot. Desktop: show every pinned tile.
    #[serde(default)]
    pub show_all: bool,
    /// Desktop: how many pinned tiles fit before Show more.
    #[serde(default)]
    pub pinned_limit: Option<i32>,
}

/// A laid out roster. Every list holds row keys.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRosterSections {
    /// What a phone pins while the person has not chosen.
    pub default_pinned_keys: Vec<String>,
    pub pinned_keys: Vec<String>,
    /// Pinned bots behind Show more.
    pub folded_pinned_count: i32,
    pub unpinned_keys: Vec<String>,
    pub visible_unpinned_keys: Vec<String>,
    /// Unpinned bots behind Show all.
    pub folded_unpinned_count: i32,
    pub hidden_keys: Vec<String>,
    pub can_pin_more: bool,
    /// The unpinned list is long enough to fold.
    pub collapsible: bool,
}

pub(crate) fn count(len: usize) -> i32 {
    i32::try_from(len).unwrap_or(i32::MAX)
}

fn keys<'a>(rows: impl IntoIterator<Item = &'a BotRosterRow>) -> Vec<String> {
    rows.into_iter().map(|row| row.key.clone()).collect()
}

/// The rows with a key, each key once.
fn unique_rows(input: &BotRosterLayoutInput) -> Vec<&BotRosterRow> {
    let mut seen = BTreeSet::new();
    input
        .rows
        .iter()
        .filter(|row| !row.key.is_empty() && seen.insert(row.key.as_str()))
        .collect()
}

/// Lays a roster out.
pub fn layout_bot_roster(input: &BotRosterLayoutInput) -> BotRosterSections {
    let rows = unique_rows(input);
    match input.style {
        BotRosterStyle::Phone => layout_phone(input, &rows),
        BotRosterStyle::Desktop => layout_desktop(input, &rows),
    }
}

/// The one bot a phone always pins. With several machines in one roster, only the first main bot is fixed.
fn fixed_main<'a>(rows: &[&'a BotRosterRow]) -> Option<&'a str> {
    rows.iter()
        .find(|row| row.is_main)
        .map(|row| row.key.as_str())
}

fn layout_phone(input: &BotRosterLayoutInput, rows: &[&BotRosterRow]) -> BotRosterSections {
    let main = fixed_main(rows);
    let is_main = |row: &BotRosterRow| main == Some(row.key.as_str());
    let (hidden, shown): (Vec<&BotRosterRow>, Vec<&BotRosterRow>) = rows
        .iter()
        .copied()
        .partition(|row| !is_main(row) && input.hidden_keys.contains(&row.key));
    let default_pinned_keys = keys(shown.iter().copied().take(PHONE_DEFAULT_PINNED));
    let chosen = input.pinned_keys.as_ref().unwrap_or(&default_pinned_keys);
    let pinned: Vec<&BotRosterRow> = shown
        .iter()
        .copied()
        .filter(|row| is_main(row))
        .chain(
            shown
                .iter()
                .copied()
                .filter(|row| !is_main(row) && chosen.contains(&row.key)),
        )
        .take(PHONE_MAX_PINNED)
        .collect();
    let pinned_keys = keys(pinned);
    let mut unpinned: Vec<&BotRosterRow> = shown
        .iter()
        .copied()
        .filter(|row| !pinned_keys.contains(&row.key))
        .collect();
    // Pins stay where they are. Equal times keep roster order.
    unpinned.sort_by_key(|row| Reverse(row.last_activity_at_ms));
    let unpinned_keys = keys(unpinned);
    let mut visible_unpinned_keys = unpinned_keys.clone();
    if !input.show_all {
        visible_unpinned_keys.truncate(PHONE_COLLAPSED_UNPINNED);
    }
    BotRosterSections {
        folded_pinned_count: 0,
        folded_unpinned_count: count(unpinned_keys.len() - visible_unpinned_keys.len()),
        hidden_keys: keys(hidden),
        can_pin_more: pinned_keys.len() < PHONE_MAX_PINNED,
        collapsible: unpinned_keys.len() > PHONE_COLLAPSED_UNPINNED,
        default_pinned_keys,
        pinned_keys,
        unpinned_keys,
        visible_unpinned_keys,
    }
}

fn layout_desktop(input: &BotRosterLayoutInput, rows: &[&BotRosterRow]) -> BotRosterSections {
    let shown: BTreeMap<&str, &BotRosterRow> = rows
        .iter()
        .filter(|row| !input.hidden_keys.contains(&row.key))
        .map(|row| (row.key.as_str(), *row))
        .collect();
    let chosen = input.pinned_keys.as_deref().unwrap_or_default();
    let mut seen = BTreeSet::new();
    let mut pinned_keys: Vec<String> = chosen
        .iter()
        .filter(|key| shown.contains_key(key.as_str()) && seen.insert(key.as_str()))
        .cloned()
        .collect();
    let mut unpinned: Vec<&BotRosterRow> = rows
        .iter()
        .copied()
        .filter(|row| shown.contains_key(row.key.as_str()) && !chosen.contains(&row.key))
        .collect();
    // The web's roster has no fixed order, so equal times go by key.
    unpinned.sort_by_key(|row| {
        (
            !row.is_main,
            Reverse(row.last_activity_at_ms),
            row.key.as_str(),
        )
    });
    let all_pinned = pinned_keys.len();
    if let (false, Some(limit)) = (input.show_all, input.pinned_limit) {
        pinned_keys.truncate(usize::try_from(limit).unwrap_or(0));
    }
    let unpinned_keys = keys(unpinned);
    BotRosterSections {
        default_pinned_keys: Vec::new(),
        folded_pinned_count: count(all_pinned - pinned_keys.len()),
        pinned_keys,
        visible_unpinned_keys: unpinned_keys.clone(),
        unpinned_keys,
        folded_unpinned_count: 0,
        hidden_keys: keys(
            rows.iter()
                .copied()
                .filter(|row| input.hidden_keys.contains(&row.key)),
        ),
        can_pin_more: true,
        collapsible: false,
    }
}

/// The pins to save after a phone pins or unpins `key`, or `None` when nothing changes: an unknown bot, the main bot,
/// a full pinned row, or a bot that is already there. The first change starts from the default pins, and pins of bots
/// that left the roster are dropped.
pub fn change_phone_pins(
    input: &BotRosterLayoutInput,
    key: &str,
    pinned: bool,
) -> Option<Vec<String>> {
    let rows = unique_rows(input);
    if fixed_main(&rows) == Some(key) || !rows.iter().any(|row| row.key == key) {
        return None;
    }
    let sections = layout_phone(input, &rows);
    let mut saved = input
        .pinned_keys
        .clone()
        .unwrap_or(sections.default_pinned_keys);
    saved.retain(|saved_key| rows.iter().any(|row| &row.key == saved_key));
    let held = saved.iter().any(|saved_key| saved_key == key);
    match (pinned, held) {
        (true, false) if sections.can_pin_more => {
            saved.push(key.to_owned());
            // Hidden bots keep their pins only while there is space, so the new pin always shows.
            while saved.len() > PHONE_MAX_PINNED {
                let hidden = saved
                    .iter()
                    .position(|saved_key| sections.hidden_keys.contains(saved_key));
                saved.remove(hidden.unwrap_or(0));
            }
            Some(saved)
        }
        (false, true) => {
            saved.retain(|saved_key| saved_key != key);
            Some(saved)
        }
        _ => None,
    }
}
