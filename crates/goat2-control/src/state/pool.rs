//! The Pool bot registry (W2-Pool-1, S1c-1): which machine's bot is the Pool's one main bot,
//! and the member bots every machine imported, with the display name the Pool gave each one.
//!
//! Main: [`Command::PoolMainClaim`] is a compare-and-set on an empty slot. The first committed
//! claim wins; every later claim (another machine racing it, or the winner retrying after a crash)
//! gets the winner back, so at most one main ever exists in a record.
//!
//! Members: [`Command::PoolMemberImport`] is keyed by (machine, bot id), so a retry gets the entry
//! it made the first time and never a second one. A name another member already shows becomes
//! `<name> (<machine>)`, then `<name> (<machine> 2)` and so on; a name that already ends in the
//! machine suffix is not suffixed again. Names compare ASCII case-insensitively: Unicode case tables
//! differ between Rust releases, and every voter must pick the same name.
//!
//! These commands are entry format 2 ([`POOL_ENTRY_VERSION`]): a build that reads only format 1
//! answers them `Unsupported` and changes nothing, so such a voter would hold another record. The
//! record therefore keeps which entry format each node applies (`entry_format_key`, written with
//! format-1 `DesiredSet`), and a node writes a Pool entry only while every voter (and the leader it
//! forwards to) has recorded format 2 and no voter change is under way; once the Pool is used, a
//! node that has not recorded it cannot become a voter (`ControlNode::set_voters`). Going back to an
//! older build after that is not supported.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{MAX_METADATA_STRING_BYTES, MachineId, json_str_len};

/// Entry format of the Pool commands.
pub const POOL_ENTRY_VERSION: u16 = 2;

/// The Pool's bots. Absent from snapshots while empty, so a record that never used the Pool
/// encodes exactly as before.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolBots {
    /// The one main bot, set once by the first committed claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<PoolMain>,
    /// Imported member bots by [`pool_member_key`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: BTreeMap<String, PoolMember>,
    /// The primary computer: the machine that holds the brain while it is awake; None = Auto
    /// (whoever holds the brain keeps it). See [`super::pool_brain`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_machine: Option<MachineId>,
    /// The brain lease: which machine's main bot may answer now ([`super::pool_brain`]). Kept
    /// after it expires, so the next grant's `lease_seq` follows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brain_lease: Option<super::PoolBrainLease>,
}

impl PoolBots {
    pub fn is_empty(&self) -> bool {
        self.main.is_none()
            && self.members.is_empty()
            && self.primary_machine.is_none()
            && self.brain_lease.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolMain {
    /// The bot's id on its own machine.
    pub bot_id: String,
    pub machine: MachineId,
    /// Token of the claiming entry (see `ControlState::token`).
    pub fence: u64,
    pub claimed_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolMember {
    pub bot_id: String,
    pub machine: MachineId,
    /// The machine's name when the bot was imported (the suffix of a renamed bot).
    pub machine_label: String,
    /// The bot's name on its machine when it was imported.
    pub source_name: String,
    /// The name the Pool shows: unique among members.
    pub name: String,
    pub fence: u64,
    pub imported_at_ms: u64,
}

/// Registry key of a member bot. Bot ids are single path segments (the host refuses others), so
/// the last `/` separates the two parts.
pub fn pool_member_key(machine: &str, bot_id: &str) -> String {
    format!("{machine}/{bot_id}")
}

/// Why a Pool command was refused (nothing applied).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoolRefusal {
    /// An id or name is empty, or a bot id is not a single path segment (or a brain ttl is 0 or
    /// above `MAX_BRAIN_TTL_MS`).
    BadField,
    /// A worker or headless machine never holds the brain or becomes the primary computer.
    Worker,
    /// The requester's clock and the record's differ by more than `MAX_BRAIN_SKEW_MS`.
    ClockSkew,
}

pub(super) fn pool_main_bytes(m: &PoolMain) -> usize {
    json_str_len(&m.bot_id)
        .saturating_add(json_str_len(&m.machine))
        .saturating_add(96)
}

pub(super) fn pool_member_bytes(key: &str, m: &PoolMember) -> usize {
    json_str_len(key)
        .saturating_add(json_str_len(&m.bot_id))
        .saturating_add(json_str_len(&m.machine))
        .saturating_add(json_str_len(&m.machine_label))
        .saturating_add(json_str_len(&m.source_name))
        .saturating_add(json_str_len(&m.name))
        .saturating_add(160)
}

/// The longest field of a Pool command, for the metadata cap.
pub(super) fn longest_field(fields: &[&str]) -> usize {
    fields.iter().map(|f| f.len()).max().unwrap_or(0)
}

pub(super) fn fields_ok(ids: &[&str], bot_id: &str) -> bool {
    ids.iter().all(|f| !f.trim().is_empty())
        && !bot_id.contains('/')
        && !bot_id.contains('\\')
        && bot_id != "."
        && bot_id != ".."
}

pub(super) fn over_cap(fields: &[&str]) -> Option<usize> {
    let longest = longest_field(fields);
    (longest > MAX_METADATA_STRING_BYTES).then_some(longest)
}

/// The name a member bot gets in the Pool: its own name when no other member shows it, else the
/// first free one of `<base> (<label>)`, `<base> (<label> 2)`, ... where `<base>` is the name
/// without any machine suffix it already carries (so a retry or a re-import never nests one).
pub fn pool_display_name(
    members: &BTreeMap<String, PoolMember>,
    name: &str,
    machine_label: &str,
) -> String {
    let name = name.trim();
    let label = machine_label.trim();
    let taken_names: std::collections::BTreeSet<String> = members
        .values()
        .map(|m| m.name.to_ascii_lowercase())
        .collect();
    let taken = |candidate: &str| taken_names.contains(&candidate.to_ascii_lowercase());
    if !taken(name) {
        return name.to_owned();
    }
    let base = strip_machine_suffix(name, label);
    let first = format!("{base} ({label})");
    if !taken(&first) {
        return first;
    }
    // At most members.len() names are taken, so one of the next members.len() + 1 is free.
    (2..=members.len() + 2)
        .map(|n| format!("{base} ({label} {n})"))
        .find(|c| !taken(c))
        .unwrap_or_else(|| format!("{base} ({label} {})", members.len() + 3))
}

/// `name` without trailing `(<label>)` / `(<label> N)` suffixes.
fn strip_machine_suffix<'a>(mut name: &'a str, label: &str) -> &'a str {
    loop {
        let Some(rest) = name.strip_suffix(')') else {
            return name;
        };
        let Some(open) = rest.rfind(" (") else {
            return name;
        };
        let inner = &rest[open + 2..];
        let head = inner
            .get(..label.len())
            .filter(|h| h.eq_ignore_ascii_case(label));
        let is_suffix = head.is_some_and(|_| {
            let tail = &inner[label.len()..];
            tail.is_empty()
                || tail
                    .strip_prefix(' ')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        });
        let base = rest[..open].trim_end();
        if !is_suffix || base.is_empty() {
            return name;
        }
        name = base;
    }
}
