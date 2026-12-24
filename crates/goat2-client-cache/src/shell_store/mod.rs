//! Indexed mobile shell card store (`shell_cards`, FTS5 `shell_cards_fts`, and materialized
//! `shell_machine_counts`, `shell_launcher_counts`, `shell_project_counts`) inside `goat2-client-cache`.
//!
//! - Atomic delta upsert/delete skips unchanged rows (0 WAL frames) and updates materialized machine,
//!   launcher, and project count tables once per affected key in the same `BEGIN IMMEDIATE` transaction.
//! - `query_cards` uses B-tree keyset pagination (`updated_at_ms DESC, thread_id ASC, machine_id ASC`,
//!   or `child_sort_rank ASC, updated_at_ms DESC, thread_id ASC, machine_id ASC` when `launcher_key` is
//!   filtered), partial indexes for roots, priority, `needs_you`, `running`, and launcher children,
//!   and FTS5 trigram search for title queries (>= 3 chars).
//! - `shell_summary` reads only the materialized count tables (O(machines + launchers + projects),
//!   independent of card count).

mod query;
mod trim;

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::error::CacheError;
use crate::model::{
    PRIORITY_FLAG_NEEDS_YOU, PRIORITY_FLAG_PROVIDER_WAIT, PRIORITY_FLAG_REMOTE_DELEGATED,
    PRIORITY_FLAG_RUNNING, PRIORITY_FLAG_UNREAD, PRIORITY_FLAG_WOKE, ShellCardKey, ShellCardRecord,
    card_child_sort_rank, card_is_priority, effective_priority_flags,
};

use query::decode_card_row;
pub(crate) use query::{
    explain_query_plan, get_shell_cards, query_cards, shell_summary, verify_shell_counts,
};
pub(crate) use trim::trim_shell_cards;

const SHELL_V4_INDEXES: &str = "
CREATE INDEX IF NOT EXISTS idx_shell_cards_root_order
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE is_root = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_root_order
    ON shell_cards (machine_id, archived, updated_at_ms DESC, thread_id ASC)
    WHERE is_root = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_project_root_order
    ON shell_cards (machine_id, project_id, archived, updated_at_ms DESC, thread_id ASC)
    WHERE is_root = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_project_root_order
    ON shell_cards (project_id, archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE is_root = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_root_priority
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE is_root = 1 AND is_priority = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_root_priority
    ON shell_cards (machine_id, archived, updated_at_ms DESC, thread_id ASC)
    WHERE is_root = 1 AND is_priority = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_priority
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE is_priority = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_priority
    ON shell_cards (machine_id, archived, updated_at_ms DESC, thread_id ASC)
    WHERE is_priority = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_launcher_children
    ON shell_cards (launcher_key, archived, child_sort_rank ASC, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE launcher_key IS NOT NULL;
";

pub(crate) const SHELL_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS shell_cards (
    machine_id TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    parent_thread_id TEXT,
    title TEXT NOT NULL,
    title_folded TEXT NOT NULL,
    cjk_bigrams TEXT,
    status TEXT NOT NULL,
    running INTEGER NOT NULL DEFAULT 0,
    needs_you INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL,
    card_seq INTEGER NOT NULL DEFAULT 0,
    payload BLOB NOT NULL DEFAULT X'',
    generation INTEGER NOT NULL,
    launcher_key TEXT,
    is_root INTEGER NOT NULL DEFAULT 1,
    priority_flags INTEGER NOT NULL DEFAULT 0,
    is_priority INTEGER NOT NULL DEFAULT 0,
    child_sort_rank INTEGER NOT NULL DEFAULT 3,
    UNIQUE (machine_id, thread_id)
);

CREATE INDEX IF NOT EXISTS idx_shell_cards_order
    ON shell_cards (updated_at_ms DESC, thread_id ASC, machine_id ASC);
CREATE INDEX IF NOT EXISTS idx_shell_cards_archived_order
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC);
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_order
    ON shell_cards (machine_id, archived, updated_at_ms DESC, thread_id ASC);
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_project_order
    ON shell_cards (machine_id, project_id, archived, updated_at_ms DESC, thread_id ASC);
CREATE INDEX IF NOT EXISTS idx_shell_cards_project_order
    ON shell_cards (project_id, archived, updated_at_ms DESC, thread_id ASC);
CREATE INDEX IF NOT EXISTS idx_shell_cards_needs_you
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE needs_you = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_running
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE running = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_parent
    ON shell_cards (machine_id, parent_thread_id, updated_at_ms DESC, thread_id ASC)
    WHERE parent_thread_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_shell_cards_root_order
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE is_root = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_root_order
    ON shell_cards (machine_id, archived, updated_at_ms DESC, thread_id ASC)
    WHERE is_root = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_project_root_order
    ON shell_cards (machine_id, project_id, archived, updated_at_ms DESC, thread_id ASC)
    WHERE is_root = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_project_root_order
    ON shell_cards (project_id, archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE is_root = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_root_priority
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE is_root = 1 AND is_priority = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_root_priority
    ON shell_cards (machine_id, archived, updated_at_ms DESC, thread_id ASC)
    WHERE is_root = 1 AND is_priority = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_priority
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE is_priority = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_priority
    ON shell_cards (machine_id, archived, updated_at_ms DESC, thread_id ASC)
    WHERE is_priority = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_launcher_children
    ON shell_cards (launcher_key, archived, child_sort_rank ASC, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE launcher_key IS NOT NULL;

CREATE VIRTUAL TABLE IF NOT EXISTS shell_cards_fts USING fts5(
    title,
    content='shell_cards',
    content_rowid='rowid',
    tokenize='trigram remove_diacritics 1'
);

CREATE TRIGGER IF NOT EXISTS shell_cards_fts_ai AFTER INSERT ON shell_cards BEGIN
    INSERT INTO shell_cards_fts(rowid, title) VALUES (new.rowid, new.title);
END;

CREATE TRIGGER IF NOT EXISTS shell_cards_fts_ad AFTER DELETE ON shell_cards BEGIN
    INSERT INTO shell_cards_fts(shell_cards_fts, rowid, title) VALUES ('delete', old.rowid, old.title);
END;

CREATE TRIGGER IF NOT EXISTS shell_cards_fts_au AFTER UPDATE OF title ON shell_cards
WHEN old.title IS NOT new.title BEGIN
    INSERT INTO shell_cards_fts(shell_cards_fts, rowid, title) VALUES ('delete', old.rowid, old.title);
    INSERT INTO shell_cards_fts(rowid, title) VALUES (new.rowid, new.title);
END;

CREATE VIRTUAL TABLE IF NOT EXISTS shell_cards_cjk_bigram_fts USING fts5(
    cjk_bigrams,
    content='shell_cards',
    content_rowid='rowid',
    tokenize='unicode61'
);

CREATE TRIGGER IF NOT EXISTS shell_cards_cjk_bigram_ai AFTER INSERT ON shell_cards
WHEN new.cjk_bigrams IS NOT NULL BEGIN
    INSERT INTO shell_cards_cjk_bigram_fts(rowid, cjk_bigrams)
    VALUES (new.rowid, new.cjk_bigrams);
END;

CREATE TRIGGER IF NOT EXISTS shell_cards_cjk_bigram_ad AFTER DELETE ON shell_cards
WHEN old.cjk_bigrams IS NOT NULL BEGIN
    INSERT INTO shell_cards_cjk_bigram_fts(shell_cards_cjk_bigram_fts, rowid, cjk_bigrams)
    VALUES ('delete', old.rowid, old.cjk_bigrams);
END;

CREATE TRIGGER IF NOT EXISTS shell_cards_cjk_bigram_au_del AFTER UPDATE OF cjk_bigrams ON shell_cards
WHEN old.cjk_bigrams IS NOT NULL AND old.cjk_bigrams IS NOT new.cjk_bigrams BEGIN
    INSERT INTO shell_cards_cjk_bigram_fts(shell_cards_cjk_bigram_fts, rowid, cjk_bigrams)
    VALUES ('delete', old.rowid, old.cjk_bigrams);
END;

CREATE TRIGGER IF NOT EXISTS shell_cards_cjk_bigram_au_ins AFTER UPDATE OF cjk_bigrams ON shell_cards
WHEN new.cjk_bigrams IS NOT NULL AND old.cjk_bigrams IS NOT new.cjk_bigrams BEGIN
    INSERT INTO shell_cards_cjk_bigram_fts(rowid, cjk_bigrams)
    VALUES (new.rowid, new.cjk_bigrams);
END;

CREATE TABLE IF NOT EXISTS shell_machine_counts (
    machine_id TEXT PRIMARY KEY NOT NULL,
    total_count INTEGER NOT NULL DEFAULT 0,
    archived_count INTEGER NOT NULL DEFAULT 0,
    running_count INTEGER NOT NULL DEFAULT 0,
    needs_you_count INTEGER NOT NULL DEFAULT 0,
    latest_updated_at_ms INTEGER NOT NULL DEFAULT 0,
    root_count INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS shell_launcher_counts (
    launcher_key TEXT PRIMARY KEY NOT NULL,
    total_count INTEGER NOT NULL DEFAULT 0,
    running_count INTEGER NOT NULL DEFAULT 0,
    needs_you_count INTEGER NOT NULL DEFAULT 0,
    unread_count INTEGER NOT NULL DEFAULT 0,
    lift_running_count INTEGER NOT NULL DEFAULT 0,
    latest_updated_at_ms INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS shell_project_counts (
    machine_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    root_count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (machine_id, project_id)
) WITHOUT ROWID;
";

const SHELL_CJK_BIGRAM_DDL: &str = "
CREATE VIRTUAL TABLE IF NOT EXISTS shell_cards_cjk_bigram_fts USING fts5(
    cjk_bigrams,
    content='shell_cards',
    content_rowid='rowid',
    tokenize='unicode61'
);

CREATE TRIGGER IF NOT EXISTS shell_cards_cjk_bigram_ai AFTER INSERT ON shell_cards
WHEN new.cjk_bigrams IS NOT NULL BEGIN
    INSERT INTO shell_cards_cjk_bigram_fts(rowid, cjk_bigrams)
    VALUES (new.rowid, new.cjk_bigrams);
END;

CREATE TRIGGER IF NOT EXISTS shell_cards_cjk_bigram_ad AFTER DELETE ON shell_cards
WHEN old.cjk_bigrams IS NOT NULL BEGIN
    INSERT INTO shell_cards_cjk_bigram_fts(shell_cards_cjk_bigram_fts, rowid, cjk_bigrams)
    VALUES ('delete', old.rowid, old.cjk_bigrams);
END;

CREATE TRIGGER IF NOT EXISTS shell_cards_cjk_bigram_au_del AFTER UPDATE OF cjk_bigrams ON shell_cards
WHEN old.cjk_bigrams IS NOT NULL AND old.cjk_bigrams IS NOT new.cjk_bigrams BEGIN
    INSERT INTO shell_cards_cjk_bigram_fts(shell_cards_cjk_bigram_fts, rowid, cjk_bigrams)
    VALUES ('delete', old.rowid, old.cjk_bigrams);
END;

CREATE TRIGGER IF NOT EXISTS shell_cards_cjk_bigram_au_ins AFTER UPDATE OF cjk_bigrams ON shell_cards
WHEN new.cjk_bigrams IS NOT NULL AND old.cjk_bigrams IS NOT new.cjk_bigrams BEGIN
    INSERT INTO shell_cards_cjk_bigram_fts(rowid, cjk_bigrams)
    VALUES (new.rowid, new.cjk_bigrams);
END;
";

/// Algorithmically composes decomposed Hangul Jamo sequences (`L + V [+ T]`, Unicode §3.12) into
/// precomposed Hangul syllables (`U+AC00..=U+D7A3`) so macOS APFS NFD titles match NFC queries.
pub(crate) fn compose_hangul_nfc(text: &str) -> String {
    const S_BASE: u32 = 0xAC00;
    const L_BASE: u32 = 0x1100;
    const V_BASE: u32 = 0x1161;
    const T_BASE: u32 = 0x11A7;
    const L_COUNT: u32 = 19;
    const V_COUNT: u32 = 21;
    const T_COUNT: u32 = 28;
    const N_COUNT: u32 = V_COUNT * T_COUNT;

    let mut out = String::with_capacity(text.len());
    let mut iter = text.chars().peekable();
    while let Some(ch) = iter.next() {
        let code = ch as u32;
        if (L_BASE..L_BASE + L_COUNT).contains(&code)
            && let Some(&next) = iter.peek()
            && (V_BASE..V_BASE + V_COUNT).contains(&(next as u32))
        {
            let l_idx = code - L_BASE;
            let v_idx = (next as u32) - V_BASE;
            iter.next();
            let t_idx = if let Some(&trail) = iter.peek() {
                let tc = trail as u32;
                if (T_BASE + 1..T_BASE + T_COUNT).contains(&tc) {
                    iter.next();
                    tc - T_BASE
                } else {
                    0
                }
            } else {
                0
            };
            let composed = S_BASE + l_idx * N_COUNT + v_idx * T_COUNT + t_idx;
            if let Some(syllable) = char::from_u32(composed) {
                out.push(syllable);
                continue;
            }
        }
        out.push(ch);
    }
    out
}

pub(crate) fn is_cjk_or_hangul(c: char) -> bool {
    let code = c as u32;
    (0x1100..=0x11FF).contains(&code)
        || (0x3040..=0x30FF).contains(&code)
        || (0x3130..=0x318F).contains(&code)
        || (0x3400..=0x4DBF).contains(&code)
        || (0x4E00..=0x9FFF).contains(&code)
        || (0xAC00..=0xD7AF).contains(&code)
        || (0xF900..=0xFAFF).contains(&code)
        || (0xFF65..=0xFF9F).contains(&code)
        || (0x20000..=0x2FA1F).contains(&code)
}

fn encode_bigram_token(a: char, b: char) -> String {
    format!("b{:06x}{:06x}", a as u32, b as u32)
}

/// Extracts deduplicated FTS5-safe CJK bigram tokens for `text`, or `None` when `text` contains no
/// CJK-bearing character pairs (leaving English/ASCII rows `NULL` with zero bigram index entries).
pub(crate) fn extract_cjk_bigrams(text: &str) -> Option<String> {
    let folded = compose_hangul_nfc(text).to_lowercase();
    let mut tokens = BTreeSet::new();
    let mut prev: Option<char> = None;
    for ch in folded.chars() {
        if let Some(before) = prev
            && !before.is_whitespace()
            && !ch.is_whitespace()
            && (is_cjk_or_hangul(before) || is_cjk_or_hangul(ch))
        {
            tokens.insert(encode_bigram_token(before, ch));
        }
        prev = Some(ch);
    }
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.into_iter().collect::<Vec<_>>().join(" "))
    }
}

/// Encodes a 2-character CJK query term into its FTS5 bigram token, or `None` if the term should
/// use the trigram index or short substring filter instead.
pub(crate) fn cjk_bigram_query_token(term: &str) -> Option<String> {
    let folded = compose_hangul_nfc(term).to_lowercase();
    let mut chars = folded.chars();
    let a = chars.next()?;
    let b = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if is_cjk_or_hangul(a) || is_cjk_or_hangul(b) {
        Some(encode_bigram_token(a, b))
    } else {
        None
    }
}

fn table_has_column(tx: &Transaction<'_>, table: &str, column: &str) -> Result<bool, CacheError> {
    let pragma = format!("PRAGMA table_info({table})");
    let mut stmt = tx.prepare(&pragma)?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Upgrades a v2 `shell_cards` table to v3 by adding `cjk_bigrams`, creating the conditional FTS5
/// bigram side index & triggers, and backfilling existing CJK-bearing rows (leaving ASCII rows
/// `NULL`).
pub(crate) fn migrate_v2_to_v3(tx: &Transaction<'_>) -> Result<(), CacheError> {
    if !table_has_column(tx, "shell_cards", "cjk_bigrams")? {
        tx.execute_batch("ALTER TABLE shell_cards ADD COLUMN cjk_bigrams TEXT;")?;
    }
    tx.execute_batch(SHELL_CJK_BIGRAM_DDL)?;
    let existing: Vec<(i64, String, String)> = {
        let mut stmt = tx.prepare("SELECT rowid, title, title_folded FROM shell_cards")?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?
    };
    let mut update =
        tx.prepare("UPDATE shell_cards SET title_folded = ?2, cjk_bigrams = ?3 WHERE rowid = ?1")?;
    for (rowid, title, old_folded) in existing {
        let bigrams = extract_cjk_bigrams(&title);
        let folded = compose_hangul_nfc(&title).to_lowercase();
        if bigrams.is_some() || folded != old_folded {
            update.execute(params![rowid, folded, bigrams])?;
        }
    }
    Ok(())
}

/// Migrates a v3 database to v4 inside the caller's `BEGIN IMMEDIATE` transaction by adding root,
/// priority, and launcher columns, materialized count tables, backfills, and partial indexes.
pub(crate) fn migrate_v3_to_v4(tx: &Transaction<'_>) -> Result<(), CacheError> {
    // Defensively backfill v3's CJK bigram index if upgrading from an intermediate pre-rebase DB.
    if !table_has_column(tx, "shell_cards", "cjk_bigrams")? {
        migrate_v2_to_v3(tx)?;
    }
    for (table, column, alter_sql) in [
        (
            "shell_cards",
            "launcher_key",
            "ALTER TABLE shell_cards ADD COLUMN launcher_key TEXT;",
        ),
        (
            "shell_cards",
            "is_root",
            "ALTER TABLE shell_cards ADD COLUMN is_root INTEGER NOT NULL DEFAULT 1;",
        ),
        (
            "shell_cards",
            "priority_flags",
            "ALTER TABLE shell_cards ADD COLUMN priority_flags INTEGER NOT NULL DEFAULT 0;",
        ),
        (
            "shell_cards",
            "is_priority",
            "ALTER TABLE shell_cards ADD COLUMN is_priority INTEGER NOT NULL DEFAULT 0;",
        ),
        (
            "shell_cards",
            "child_sort_rank",
            "ALTER TABLE shell_cards ADD COLUMN child_sort_rank INTEGER NOT NULL DEFAULT 3;",
        ),
        (
            "shell_machine_counts",
            "root_count",
            "ALTER TABLE shell_machine_counts ADD COLUMN root_count INTEGER NOT NULL DEFAULT 0;",
        ),
    ] {
        if !table_has_column(tx, table, column)? {
            tx.execute_batch(alter_sql)?;
        }
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS shell_launcher_counts (
             launcher_key TEXT PRIMARY KEY NOT NULL,
             total_count INTEGER NOT NULL DEFAULT 0,
             running_count INTEGER NOT NULL DEFAULT 0,
             needs_you_count INTEGER NOT NULL DEFAULT 0,
             unread_count INTEGER NOT NULL DEFAULT 0,
             lift_running_count INTEGER NOT NULL DEFAULT 0,
             latest_updated_at_ms INTEGER NOT NULL DEFAULT 0
         ) WITHOUT ROWID;

         CREATE TABLE IF NOT EXISTS shell_project_counts (
             machine_id TEXT NOT NULL,
             project_id TEXT NOT NULL,
             root_count INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (machine_id, project_id)
         ) WITHOUT ROWID;

         UPDATE shell_cards
         SET priority_flags = (CASE WHEN needs_you != 0 THEN 1 ELSE 0 END)
                            | (CASE WHEN running != 0 THEN 2 ELSE 0 END),
             is_priority = CASE WHEN archived = 0 AND (needs_you != 0 OR running != 0) THEN 1 ELSE 0 END,
             child_sort_rank = CASE
                 WHEN needs_you != 0 THEN 0
                 WHEN running != 0 THEN 1
                 ELSE 3
             END
         WHERE needs_you != 0 OR running != 0;

         UPDATE shell_machine_counts
         SET root_count = COALESCE((
             SELECT COUNT(*)
             FROM shell_cards c
             WHERE c.machine_id = shell_machine_counts.machine_id
               AND c.archived = 0
               AND c.is_root = 1
         ), 0);

         DELETE FROM shell_project_counts;
         INSERT INTO shell_project_counts (machine_id, project_id, root_count)
         SELECT machine_id, project_id, COUNT(*)
         FROM shell_cards
         WHERE archived = 0 AND is_root = 1
         GROUP BY machine_id, project_id;",
    )?;
    tx.execute_batch(SHELL_V4_INDEXES)?;
    Ok(())
}

#[derive(Default)]
struct MachineDelta {
    active: i64,
    archived: i64,
    running: i64,
    needs_you: i64,
    root: i64,
    max_added_ts: Option<i64>,
    recompute_latest: bool,
}

impl MachineDelta {
    fn add_card(
        &mut self,
        archived: bool,
        running: bool,
        needs_you: bool,
        is_root: bool,
        updated_at_ms: i64,
    ) {
        if archived {
            self.archived += 1;
        } else {
            self.active += 1;
            if running {
                self.running += 1;
            }
            if needs_you {
                self.needs_you += 1;
            }
            if is_root {
                self.root += 1;
            }
        }
        self.max_added_ts = Some(
            self.max_added_ts
                .map_or(updated_at_ms, |prev| prev.max(updated_at_ms)),
        );
    }

    fn remove_card(
        &mut self,
        archived: bool,
        running: bool,
        needs_you: bool,
        is_root: bool,
        recompute_latest: bool,
    ) {
        if archived {
            self.archived -= 1;
        } else {
            self.active -= 1;
            if running {
                self.running -= 1;
            }
            if needs_you {
                self.needs_you -= 1;
            }
            if is_root {
                self.root -= 1;
            }
        }
        if recompute_latest {
            self.recompute_latest = true;
        }
    }
}

#[derive(Default)]
struct LauncherDelta {
    total: i64,
    running: i64,
    needs_you: i64,
    unread: i64,
    lift_running: i64,
    max_added_ts: Option<i64>,
    recompute_latest: bool,
}

fn launcher_counter_flags(eff_flags: u32) -> (bool, bool, bool, bool) {
    let needs_you = (eff_flags & PRIORITY_FLAG_NEEDS_YOU) != 0;
    let running =
        !needs_you && (eff_flags & (PRIORITY_FLAG_RUNNING | PRIORITY_FLAG_PROVIDER_WAIT)) != 0;
    let remote_delegated = (eff_flags & PRIORITY_FLAG_REMOTE_DELEGATED) != 0;
    let unread =
        (eff_flags & (PRIORITY_FLAG_UNREAD | PRIORITY_FLAG_WOKE)) != 0 && !remote_delegated;
    let lift_running = running && !remote_delegated;
    (running, needs_you, unread, lift_running)
}

impl LauncherDelta {
    fn add_card(&mut self, eff_flags: u32, updated_at_ms: i64) {
        self.total += 1;
        let (running, needs_you, unread, lift_running) = launcher_counter_flags(eff_flags);
        if running {
            self.running += 1;
        }
        if needs_you {
            self.needs_you += 1;
        }
        if unread {
            self.unread += 1;
        }
        if lift_running {
            self.lift_running += 1;
        }
        self.max_added_ts = Some(
            self.max_added_ts
                .map_or(updated_at_ms, |prev| prev.max(updated_at_ms)),
        );
    }

    fn remove_card(&mut self, eff_flags: u32, recompute_latest: bool) {
        self.total -= 1;
        let (running, needs_you, unread, lift_running) = launcher_counter_flags(eff_flags);
        if running {
            self.running -= 1;
        }
        if needs_you {
            self.needs_you -= 1;
        }
        if unread {
            self.unread -= 1;
        }
        if lift_running {
            self.lift_running -= 1;
        }
        if recompute_latest {
            self.recompute_latest = true;
        }
    }
}

pub(crate) fn upsert_shell_cards(
    conn: &Connection,
    cards: &[ShellCardRecord],
    generation: u64,
    between_ops: &mut dyn FnMut() -> Result<(), CacheError>,
) -> Result<(), CacheError> {
    if cards.is_empty() {
        return Ok(());
    }
    let gen_sql = i64::try_from(generation).unwrap_or(i64::MAX);
    let mut machine_deltas: BTreeMap<String, MachineDelta> = BTreeMap::new();
    let mut launcher_deltas: BTreeMap<String, LauncherDelta> = BTreeMap::new();
    let mut project_deltas: BTreeMap<(String, String), i64> = BTreeMap::new();

    for card in cards {
        between_ops()?;
        let existing = load_card(conn, &card.machine_id, &card.thread_id)?;
        let eff_flags = effective_priority_flags(card.priority_flags, card.needs_you, card.running);
        let is_priority = card_is_priority(card.archived, eff_flags);
        let child_sort_rank = card_child_sort_rank(eff_flags);

        if let Some(prev) = &existing {
            // Index-only live UI updates omit `payload` (`[]`) and `card_seq` (`0`); preserve the
            // stored resumable baseline payload & sequence so live metadata refreshes never corrupt
            // cold-start baselines and unchanged index updates still skip WAL frames.
            let effective_payload = if card.payload.is_empty() && !prev.payload.is_empty() {
                prev.payload.as_slice()
            } else {
                card.payload.as_slice()
            };
            let effective_card_seq = if card.card_seq == 0 && prev.card_seq != 0 {
                prev.card_seq
            } else {
                card.card_seq
            };
            if prev.project_id == card.project_id
                && prev.parent_thread_id == card.parent_thread_id
                && prev.title == card.title
                && prev.status == card.status
                && prev.running == card.running
                && prev.needs_you == card.needs_you
                && prev.archived == card.archived
                && prev.updated_at_ms == card.updated_at_ms
                && prev.card_seq == effective_card_seq
                && prev.payload.as_slice() == effective_payload
                && prev.launcher_key == card.launcher_key
                && prev.is_root == card.is_root
                && prev.priority_flags == card.priority_flags
            {
                // Identical row: skip completely so no WAL frames or FTS5 work are written.
                continue;
            }
            let title_folded = compose_hangul_nfc(&card.title).to_lowercase();
            let cjk_bigrams = extract_cjk_bigrams(&card.title);
            conn.prepare_cached(
                "UPDATE shell_cards SET
                     project_id = ?3,
                     parent_thread_id = ?4,
                     title = ?5,
                     title_folded = ?6,
                     cjk_bigrams = ?7,
                     status = ?8,
                     running = ?9,
                     needs_you = ?10,
                     archived = ?11,
                     updated_at_ms = ?12,
                     card_seq = ?13,
                     payload = ?14,
                     generation = ?15,
                     launcher_key = ?16,
                     is_root = ?17,
                     priority_flags = ?18,
                     is_priority = ?19,
                     child_sort_rank = ?20
                 WHERE machine_id = ?1 AND thread_id = ?2",
            )?
            .execute(params![
                card.machine_id,
                card.thread_id,
                card.project_id,
                card.parent_thread_id,
                card.title,
                title_folded,
                cjk_bigrams,
                card.status,
                i64::from(card.running),
                i64::from(card.needs_you),
                i64::from(card.archived),
                card.updated_at_ms,
                i64::try_from(effective_card_seq).unwrap_or(i64::MAX),
                effective_payload,
                gen_sql,
                card.launcher_key,
                i64::from(card.is_root),
                i64::from(card.priority_flags),
                i64::from(is_priority),
                i64::from(child_sort_rank),
            ])?;
            let entry = machine_deltas.entry(card.machine_id.clone()).or_default();
            entry.remove_card(
                prev.archived,
                prev.running,
                prev.needs_you,
                prev.is_root,
                card.updated_at_ms < prev.updated_at_ms,
            );
            entry.add_card(
                card.archived,
                card.running,
                card.needs_you,
                card.is_root,
                card.updated_at_ms,
            );

            let prev_eff =
                effective_priority_flags(prev.priority_flags, prev.needs_you, prev.running);
            let prev_lk = (!prev.archived)
                .then_some(prev.launcher_key.as_deref())
                .flatten();
            let next_lk = (!card.archived)
                .then_some(card.launcher_key.as_deref())
                .flatten();
            match (prev_lk, next_lk) {
                (Some(pk), Some(nk)) if pk == nk => {
                    let le = launcher_deltas.entry(nk.to_owned()).or_default();
                    le.remove_card(prev_eff, card.updated_at_ms < prev.updated_at_ms);
                    le.add_card(eff_flags, card.updated_at_ms);
                }
                (prev_opt, next_opt) => {
                    if let Some(pk) = prev_opt {
                        launcher_deltas
                            .entry(pk.to_owned())
                            .or_default()
                            .remove_card(prev_eff, true);
                    }
                    if let Some(nk) = next_opt {
                        launcher_deltas
                            .entry(nk.to_owned())
                            .or_default()
                            .add_card(eff_flags, card.updated_at_ms);
                    }
                }
            }

            if !prev.archived && prev.is_root {
                *project_deltas
                    .entry((prev.machine_id.clone(), prev.project_id.clone()))
                    .or_default() -= 1;
            }
            if !card.archived && card.is_root {
                *project_deltas
                    .entry((card.machine_id.clone(), card.project_id.clone()))
                    .or_default() += 1;
            }
        } else {
            let title_folded = compose_hangul_nfc(&card.title).to_lowercase();
            let cjk_bigrams = extract_cjk_bigrams(&card.title);
            conn.prepare_cached(
                "INSERT INTO shell_cards (
                     machine_id, thread_id, project_id, parent_thread_id,
                     title, title_folded, cjk_bigrams, status, running, needs_you, archived,
                     updated_at_ms, card_seq, payload, generation,
                     launcher_key, is_root, priority_flags, is_priority, child_sort_rank
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            )?
            .execute(params![
                card.machine_id,
                card.thread_id,
                card.project_id,
                card.parent_thread_id,
                card.title,
                title_folded,
                cjk_bigrams,
                card.status,
                i64::from(card.running),
                i64::from(card.needs_you),
                i64::from(card.archived),
                card.updated_at_ms,
                i64::try_from(card.card_seq).unwrap_or(i64::MAX),
                card.payload,
                gen_sql,
                card.launcher_key,
                i64::from(card.is_root),
                i64::from(card.priority_flags),
                i64::from(is_priority),
                i64::from(child_sort_rank),
            ])?;
            let entry = machine_deltas.entry(card.machine_id.clone()).or_default();
            entry.add_card(
                card.archived,
                card.running,
                card.needs_you,
                card.is_root,
                card.updated_at_ms,
            );
            if !card.archived {
                if let Some(lk) = card.launcher_key.as_deref() {
                    launcher_deltas
                        .entry(lk.to_owned())
                        .or_default()
                        .add_card(eff_flags, card.updated_at_ms);
                }
                if card.is_root {
                    *project_deltas
                        .entry((card.machine_id.clone(), card.project_id.clone()))
                        .or_default() += 1;
                }
            }
        }
    }

    apply_machine_deltas(conn, &machine_deltas)?;
    apply_launcher_deltas(conn, &launcher_deltas)?;
    apply_project_deltas(conn, &project_deltas)?;
    Ok(())
}

struct DeletedCardMeta {
    archived: bool,
    running: bool,
    needs_you: bool,
    project_id: String,
    launcher_key: Option<String>,
    is_root: bool,
    priority_flags: u32,
}

pub(crate) fn delete_shell_cards(
    conn: &Connection,
    keys: &[ShellCardKey],
    between_ops: &mut dyn FnMut() -> Result<(), CacheError>,
) -> Result<(), CacheError> {
    if keys.is_empty() {
        return Ok(());
    }
    let mut machine_deltas: BTreeMap<String, MachineDelta> = BTreeMap::new();
    let mut launcher_deltas: BTreeMap<String, LauncherDelta> = BTreeMap::new();
    let mut project_deltas: BTreeMap<(String, String), i64> = BTreeMap::new();

    for key in keys {
        between_ops()?;
        let existing: Option<DeletedCardMeta> = conn
            .prepare_cached(
                "SELECT archived, running, needs_you, project_id, launcher_key, is_root, priority_flags
                 FROM shell_cards
                 WHERE machine_id = ?1 AND thread_id = ?2",
            )?
            .query_row(params![key.machine_id, key.thread_id], |row| {
                Ok(DeletedCardMeta {
                    archived: row.get::<_, i64>(0)? != 0,
                    running: row.get::<_, i64>(1)? != 0,
                    needs_you: row.get::<_, i64>(2)? != 0,
                    project_id: row.get(3)?,
                    launcher_key: row.get(4)?,
                    is_root: row.get::<_, i64>(5)? != 0,
                    priority_flags: u32::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
                })
            })
            .optional()?;
        let Some(meta) = existing else {
            continue;
        };

        conn.prepare_cached("DELETE FROM shell_cards WHERE machine_id = ?1 AND thread_id = ?2")?
            .execute(params![key.machine_id, key.thread_id])?;
        let entry = machine_deltas.entry(key.machine_id.clone()).or_default();
        entry.remove_card(
            meta.archived,
            meta.running,
            meta.needs_you,
            meta.is_root,
            true,
        );

        if !meta.archived {
            if let Some(lk) = meta.launcher_key {
                let eff =
                    effective_priority_flags(meta.priority_flags, meta.needs_you, meta.running);
                launcher_deltas
                    .entry(lk)
                    .or_default()
                    .remove_card(eff, true);
            }
            if meta.is_root {
                *project_deltas
                    .entry((key.machine_id.clone(), meta.project_id))
                    .or_default() -= 1;
            }
        }
    }
    apply_machine_deltas(conn, &machine_deltas)?;
    apply_launcher_deltas(conn, &launcher_deltas)?;
    apply_project_deltas(conn, &project_deltas)?;
    Ok(())
}

pub(crate) fn clear_shell_machine(conn: &Connection, machine_id: &str) -> Result<(), CacheError> {
    // Capture cross-machine launcher deltas before removing rows from `shell_cards`, since a
    // machine may host folded children belonging to a launcher on another machine.
    let mut launcher_deltas: BTreeMap<String, LauncherDelta> = BTreeMap::new();
    {
        let mut stmt = conn.prepare_cached(
            "SELECT launcher_key, running, needs_you, priority_flags
             FROM shell_cards
             WHERE machine_id = ?1 AND archived = 0 AND launcher_key IS NOT NULL",
        )?;
        let rows = stmt.query_map(params![machine_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (lk, running, needs_you, priority_flags) = row?;
            let eff = effective_priority_flags(
                u32::try_from(priority_flags).unwrap_or(0),
                needs_you != 0,
                running != 0,
            );
            launcher_deltas
                .entry(lk)
                .or_default()
                .remove_card(eff, true);
        }
    }

    conn.prepare_cached("DELETE FROM shell_cards WHERE machine_id = ?1")?
        .execute(params![machine_id])?;
    conn.prepare_cached("DELETE FROM shell_machine_counts WHERE machine_id = ?1")?
        .execute(params![machine_id])?;
    conn.prepare_cached("DELETE FROM shell_project_counts WHERE machine_id = ?1")?
        .execute(params![machine_id])?;
    apply_launcher_deltas(conn, &launcher_deltas)?;
    Ok(())
}

pub(crate) fn clear_all_shell_cards(conn: &Connection) -> Result<(), CacheError> {
    conn.prepare_cached("DELETE FROM shell_cards")?
        .execute([])?;
    conn.prepare_cached("DELETE FROM shell_machine_counts")?
        .execute([])?;
    conn.prepare_cached("DELETE FROM shell_launcher_counts")?
        .execute([])?;
    conn.prepare_cached("DELETE FROM shell_project_counts")?
        .execute([])?;
    Ok(())
}

fn apply_machine_deltas(
    conn: &Connection,
    deltas: &BTreeMap<String, MachineDelta>,
) -> Result<(), CacheError> {
    for (machine_id, delta) in deltas {
        let current: Option<(i64, i64, i64, i64, i64, i64)> = conn
            .prepare_cached(
                "SELECT total_count, archived_count, running_count, needs_you_count, latest_updated_at_ms, root_count
                 FROM shell_machine_counts WHERE machine_id = ?1",
            )?
            .query_row(params![machine_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .optional()?;

        let (base_active, base_archived, base_running, base_needs_you, base_latest, base_root) =
            match current {
                Some((a, ar, r, ny, latest, root)) => (a, ar, r, ny, Some(latest), root),
                None => (0, 0, 0, 0, None, 0),
            };
        let next_active = (base_active + delta.active).max(0);
        let next_archived = (base_archived + delta.archived).max(0);
        let next_running = (base_running + delta.running).max(0);
        let next_needs_you = (base_needs_you + delta.needs_you).max(0);
        let next_root = (base_root + delta.root).max(0);

        if next_active == 0 && next_archived == 0 {
            if current.is_some() {
                conn.prepare_cached("DELETE FROM shell_machine_counts WHERE machine_id = ?1")?
                    .execute(params![machine_id])?;
            }
            continue;
        }

        if let Some(prev_latest) = base_latest
            && delta.active == 0
            && delta.archived == 0
            && delta.running == 0
            && delta.needs_you == 0
            && delta.root == 0
            && !delta.recompute_latest
            && delta.max_added_ts.is_none_or(|added| added <= prev_latest)
        {
            continue;
        }

        let next_latest = if delta.recompute_latest {
            conn.prepare_cached(
                "SELECT COALESCE(MAX(updated_at_ms), 0) FROM shell_cards WHERE machine_id = ?1",
            )?
            .query_row(params![machine_id], |row| row.get::<_, i64>(0))?
        } else {
            match (base_latest, delta.max_added_ts) {
                (Some(prev), Some(added)) => prev.max(added),
                (Some(prev), None) => prev,
                (None, Some(added)) => added,
                (None, None) => 0,
            }
        };

        conn.prepare_cached(
            "INSERT INTO shell_machine_counts (
                 machine_id, total_count, archived_count, running_count, needs_you_count, latest_updated_at_ms, root_count
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(machine_id) DO UPDATE SET
                 total_count = excluded.total_count,
                 archived_count = excluded.archived_count,
                 running_count = excluded.running_count,
                 needs_you_count = excluded.needs_you_count,
                 latest_updated_at_ms = excluded.latest_updated_at_ms,
                 root_count = excluded.root_count",
        )?
        .execute(params![
            machine_id,
            next_active,
            next_archived,
            next_running,
            next_needs_you,
            next_latest,
            next_root,
        ])?;
    }
    Ok(())
}

fn apply_launcher_deltas(
    conn: &Connection,
    deltas: &BTreeMap<String, LauncherDelta>,
) -> Result<(), CacheError> {
    for (launcher_key, delta) in deltas {
        let current: Option<(i64, i64, i64, i64, i64, i64)> = conn
            .prepare_cached(
                "SELECT total_count, running_count, needs_you_count, unread_count, lift_running_count, latest_updated_at_ms
                 FROM shell_launcher_counts WHERE launcher_key = ?1",
            )?
            .query_row(params![launcher_key], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .optional()?;

        let (base_total, base_running, base_needs_you, base_unread, base_lift_running, base_latest) =
            match current {
                Some((t, r, ny, u, lr, latest)) => (t, r, ny, u, lr, Some(latest)),
                None => (0, 0, 0, 0, 0, None),
            };
        let next_total = (base_total + delta.total).max(0);
        let next_running = (base_running + delta.running).max(0);
        let next_needs_you = (base_needs_you + delta.needs_you).max(0);
        let next_unread = (base_unread + delta.unread).max(0);
        let next_lift_running = (base_lift_running + delta.lift_running).max(0);

        if next_total == 0 {
            if current.is_some() {
                conn.prepare_cached("DELETE FROM shell_launcher_counts WHERE launcher_key = ?1")?
                    .execute(params![launcher_key])?;
            }
            continue;
        }

        if let Some(prev_latest) = base_latest
            && delta.total == 0
            && delta.running == 0
            && delta.needs_you == 0
            && delta.unread == 0
            && delta.lift_running == 0
            && !delta.recompute_latest
            && delta.max_added_ts.is_none_or(|added| added <= prev_latest)
        {
            continue;
        }

        let next_latest = if delta.recompute_latest {
            conn.prepare_cached(
                "SELECT COALESCE(MAX(updated_at_ms), 0)
                 FROM shell_cards
                 WHERE launcher_key IS NOT NULL AND launcher_key = ?1 AND archived = 0",
            )?
            .query_row(params![launcher_key], |row| row.get::<_, i64>(0))?
        } else {
            match (base_latest, delta.max_added_ts) {
                (Some(prev), Some(added)) => prev.max(added),
                (Some(prev), None) => prev,
                (None, Some(added)) => added,
                (None, None) => 0,
            }
        };

        conn.prepare_cached(
            "INSERT INTO shell_launcher_counts (
                 launcher_key, total_count, running_count, needs_you_count, unread_count, lift_running_count, latest_updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(launcher_key) DO UPDATE SET
                 total_count = excluded.total_count,
                 running_count = excluded.running_count,
                 needs_you_count = excluded.needs_you_count,
                 unread_count = excluded.unread_count,
                 lift_running_count = excluded.lift_running_count,
                 latest_updated_at_ms = excluded.latest_updated_at_ms",
        )?
        .execute(params![
            launcher_key,
            next_total,
            next_running,
            next_needs_you,
            next_unread,
            next_lift_running,
            next_latest,
        ])?;
    }
    Ok(())
}

fn apply_project_deltas(
    conn: &Connection,
    deltas: &BTreeMap<(String, String), i64>,
) -> Result<(), CacheError> {
    for ((machine_id, project_id), &delta) in deltas {
        if delta == 0 {
            continue;
        }
        let current: Option<i64> = conn
            .prepare_cached(
                "SELECT root_count FROM shell_project_counts WHERE machine_id = ?1 AND project_id = ?2",
            )?
            .query_row(params![machine_id, project_id], |row| row.get(0))
            .optional()?;

        let next_root = (current.unwrap_or(0) + delta).max(0);
        if next_root == 0 {
            if current.is_some() {
                conn.prepare_cached(
                    "DELETE FROM shell_project_counts WHERE machine_id = ?1 AND project_id = ?2",
                )?
                .execute(params![machine_id, project_id])?;
            }
            continue;
        }

        conn.prepare_cached(
            "INSERT INTO shell_project_counts (machine_id, project_id, root_count)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(machine_id, project_id) DO UPDATE SET
                 root_count = excluded.root_count",
        )?
        .execute(params![machine_id, project_id, next_root])?;
    }
    Ok(())
}

fn load_card(
    conn: &Connection,
    machine_id: &str,
    thread_id: &str,
) -> Result<Option<ShellCardRecord>, CacheError> {
    let row = conn
        .prepare_cached(
            "SELECT machine_id, thread_id, project_id, parent_thread_id,
                    title, status, running, needs_you, archived,
                    updated_at_ms, card_seq, payload,
                    launcher_key, is_root, priority_flags
             FROM shell_cards
             WHERE machine_id = ?1 AND thread_id = ?2",
        )?
        .query_row(params![machine_id, thread_id], decode_card_row)
        .optional()?;
    Ok(row)
}
