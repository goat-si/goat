//! Thread boards in a Hub move (Board W2 C05, P0-04). The boards owned by the moved conversations
//! travel as their journals (`board.jsonl`, the authoritative record: events, memberships with
//! `joinedAtSeq` and `membershipGeneration`, parked waiters, delivery receipts, plan revisions and the
//! effective wake policy in its header), with the push wakes still waiting in this machine's outbox
//! and the wake receipts of the moved threads. Free text is redacted; ids are never rewritten except
//! the moved threads', which the destination renames with the rest of the conversation. Snapshots
//! are derived, so the destination rebuilds them from the journal on first open.

use super::*;
use goat2_contracts::BoardId;
use goat2_host_peer::board_wake::{
    BoardWakeOutbox, BoardWakeReceipts, OutboxEntry, WakeReceipt, rethread_wake_id,
};
use serde_json::Value;

const VERSION: u32 = 1;
/// The fields of a journal line that hold a person's or an agent's words.
const FREE_TEXT: [&str; 3] = ["text", "title", "line"];

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Boards {
    v: u32,
    /// By owner thread, as named on the source.
    boards: BTreeMap<ThreadId, Board>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    outbox: Vec<OutboxEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    receipts: Vec<(String, WakeReceipt)>,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Board {
    /// SHA-256 of the journal lines below, one per line, each followed by a newline.
    sha256: String,
    lines: Vec<Value>,
}

fn journal(host: &Host, owner: &ThreadId) -> PathBuf {
    host.board()
        .threads_root()
        .join(owner.as_str())
        .join("board")
        .join("board.jsonl")
}

fn encode(lines: &[Value]) -> ResultOf<Vec<u8>> {
    let mut bytes = Vec::new();
    for line in lines {
        serde_json::to_writer(&mut bytes, line).map_err(|_| "cannot encode Hub board")?;
        bytes.push(b'\n');
    }
    Ok(bytes)
}

fn scrub(host: &Host, value: &mut Value, free: bool) -> ResultOf<()> {
    match value {
        Value::String(s) if free => *s = redact(host, s),
        Value::Array(items) => {
            for item in items {
                scrub(host, item, free)?;
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if redact(host, key) != *key {
                    return Err("secret in Hub board identity".into());
                }
                scrub(host, item, free || FREE_TEXT.contains(&key.as_str()))?;
            }
        }
        _ => (),
    }
    Ok(())
}

/// Only needed when a live probe found an older peer. Avoid exporting the
/// entire history on each retry of an unprotected revision. A board created
/// after admission is covered by the separate check of the sealed export.
pub(in crate::bot::auto_hub) async fn required(host: &Host, roster: &Roster) -> ResultOf<bool> {
    let (host, roster) = (host.clone(), roster.clone());
    tokio::task::spawn_blocking(move || {
        let bots: BTreeSet<_> = roster.values().map(BotId::new).collect();
        for card in host.store().cards() {
            let Some(id) = card.bot_id.as_ref().filter(|id| bots.contains(id)) else {
                continue;
            };
            if card.machine.is_some() || card.kind != goat2_contracts::ThreadKind::Bot {
                continue;
            }
            let owned = host.bot(id).is_some_and(|bot| bot.owns_chat(&card.id));
            if !owned && !history::channel(&card.id) {
                continue;
            }
            let Some(bytes) = scoped(&host.options().data_dir, &journal(&host, &card.id))? else {
                continue;
            };
            if bytes.is_empty()
                || (!bytes.contains(&b'\n')
                    && serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_err())
            {
                continue;
            }
            if owned || channels::capture(&host, &card.id)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    })
    .await
    .map_err(|_| "Hub board lookup interrupted")?
}

/// The boards of `threads` (the moved conversations) and their wake state. None when they have none,
/// so a move without boards keeps the manifest an older Hub reads.
pub(super) fn capture(host: &Host, threads: &BTreeSet<ThreadId>) -> ResultOf<Option<Boards>> {
    let root = &host.options().data_dir;
    let mut boards = BTreeMap::new();
    for owner in threads {
        let Some(bytes) = scoped(root, &journal(host, owner))? else {
            continue;
        };
        // As the journal's own recovery reads it: every newline-terminated record, and a final one
        // without its newline when it is a complete record; an incomplete fragment (an append in
        // flight) is not committed and stays behind.
        let mut lines = Vec::new();
        let mut raws: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
        let tail = raws.pop().filter(|t| !t.is_empty());
        for raw in raws {
            lines.push(serde_json::from_slice(raw).map_err(|_| "corrupt Hub board")?);
        }
        if let Some(record) = tail.and_then(|t| serde_json::from_slice::<Value>(t).ok()) {
            lines.push(record);
        }
        for line in &mut lines {
            scrub(host, line, false)?;
            // The manifest is canonical (sorted keys), so the digest is over the sorted lines.
            line.sort_all_objects();
        }
        if lines.is_empty() {
            continue;
        }
        let sha256 = hash(&encode(&lines)?);
        boards.insert(owner.clone(), Board { sha256, lines });
    }
    if boards.is_empty() {
        return Ok(None);
    }
    let ids: BTreeSet<_> = boards.keys().map(BoardId::for_owner).collect();
    let data = &host.options().data_dir;
    let outbox = BoardWakeOutbox::at(data)
        .export(&ids)
        .map_err(|_| "unreadable board wake outbox")?;
    let receipts = BoardWakeReceipts::at(data)
        .export(threads)
        .map_err(|_| "unreadable board wake receipts")?;
    Ok(Some(Boards {
        v: VERSION,
        boards,
        outbox,
        receipts,
    }))
}

fn renamed(map: &BTreeMap<ThreadId, ThreadId>, s: &str) -> Option<String> {
    let thread = |id: &str| map.get(&ThreadId::new(id)).map(|t| t.as_str().to_owned());
    thread(s)
        .or_else(|| {
            s.strip_prefix(goat2_contracts::BOARD_ID_PREFIX)
                .and_then(thread)
                .map(|t| format!("{}{t}", goat2_contracts::BOARD_ID_PREFIX))
        })
        .or_else(|| {
            s.strip_prefix("thread:")
                .and_then(thread)
                .map(|t| format!("thread:{t}"))
        })
}

/// The journal fields that name a thread or a board (events, memberships, plans, idempotency keys).
const IDENTITY: [&str; 4] = ["boardId", "threadKey", "ownerThreadId", "principalKey"];

/// Renames the moved threads where an identity field names them, and nowhere else (a message whose
/// text happens to be a thread id stays as written).
fn rename(map: &BTreeMap<ThreadId, ThreadId>, value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|v| rename(map, v)),
        Value::Object(fields) => {
            for (key, field) in fields.iter_mut() {
                match field {
                    Value::String(s) if IDENTITY.contains(&key.as_str()) => {
                        if let Some(new) = renamed(map, s) {
                            *s = new;
                        }
                    }
                    _ => rename(map, field),
                }
            }
        }
        _ => (),
    }
}

impl Boards {
    /// Checks the snapshot against the move's mapping: every board belongs to a moved conversation,
    /// every journal is whole and matches its digest, and every wake and receipt is one of theirs.
    pub(super) fn validate(&self, map: &Mapping) -> ResultOf<()> {
        if self.v != VERSION || self.boards.is_empty() {
            return Err("unsupported Hub board format".into());
        }
        for (owner, board) in &self.boards {
            let header = board.lines.first().ok_or("empty Hub board")?;
            if !map.threads.contains_key(owner)
                || header.get("kind").and_then(Value::as_str) != Some("header")
                || board
                    .lines
                    .iter()
                    .any(|l| l.get("v").and_then(Value::as_u64) != Some(1))
                || hash(&encode(&board.lines)?) != board.sha256
            {
                return Err("invalid Hub board".into());
            }
        }
        let owners: BTreeSet<_> = self.boards.keys().map(BoardId::for_owner).collect();
        if self
            .outbox
            .iter()
            .any(|e| !owners.contains(&e.wake.board_id) || !e.wake.valid())
            || self
                .receipts
                .iter()
                .any(|(_, r)| !map.threads.contains_key(&r.thread_id))
        {
            return Err("unscoped Hub board wake".into());
        }
        Ok(())
    }

    /// Writes the renamed journals (create-only: an identical replay passes, a different board under
    /// the same name refuses), then the wakes and receipts. Runs before the move's `active` receipt.
    pub(super) fn install(&self, host: &Host, map: &Mapping) -> ResultOf<()> {
        self.validate(map)?;
        let root = &host.options().data_dir;
        for (owner, board) in &self.boards {
            let mut lines = board.lines.clone();
            lines.iter_mut().for_each(|l| rename(&map.threads, l));
            let path = journal(host, &map.threads[owner]);
            directory(root, path.parent().ok_or("missing board folder")?, true)?;
            publish(&path, &encode(&lines)?)?;
        }
        let moved = |t: &ThreadId| map.threads.get(t).cloned().unwrap_or_else(|| t.clone());
        let outbox = self.outbox.iter().map(|e| {
            let owner = e.wake.board_id.owner_thread_id().map(|t| moved(&t));
            let board = owner.map_or(e.wake.board_id.clone(), |t| BoardId::for_owner(&t));
            OutboxEntry {
                wake: e.wake.moved(board, moved(&e.wake.thread_id)),
                ..e.clone()
            }
        });
        let receipts = self.receipts.iter().filter_map(|(key, r)| {
            let to = moved(&r.thread_id);
            let key = rethread_wake_id(key, &r.thread_id, &to)?;
            Some((
                key,
                WakeReceipt {
                    thread_id: to,
                    ..r.clone()
                },
            ))
        });
        let data = &host.options().data_dir;
        BoardWakeOutbox::at(data)
            .import(outbox.collect())
            .map_err(|_| "cannot keep moved board wakes")?;
        BoardWakeReceipts::at(data)
            .import(receipts.collect())
            .map_err(|_| "cannot keep moved board wake receipts".into())
    }
}

#[cfg(test)]
#[path = "boards_tests.rs"]
pub(crate) mod tests;
