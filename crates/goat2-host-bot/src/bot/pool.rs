//! Joining a Pool (W2-Pool-1, S1c-1): the bots of a machine that joins a Pool are merged into it
//! by fixed rules, never by asking each time.
//!
//! A Pool is a control record (goat2-control) with more than one machine. Its one main bot is
//! decided in the record by compare-and-set ([`Command::PoolMainClaim`]): a machine claims its
//! main bot as soon as its record is active, and the machine that formed the record alone decides
//! first (below), so it keeps its main bot and a machine that joins later loses the claim. A
//! machine whose control record is off does nothing here (no file, no change).
//!
//! Automatic fleets apply the committed roster instead (see `pool_auto.rs`). They preserve
//! every losing main and its queues, and never import ordinary local members.
//!
//! On a manual machine that lost the claim:
//! - A main bot with no conversation (no message, run or item in any of its chats, its session
//!   thread and every chat tab; also no notes, no instructions and no scheduled task, or it would
//!   not be empty) is removed (case A).
//! - Any other main bot becomes an archived member bot `<name> archive (<machine>)` with its
//!   conversation and notes kept, and a one-line notice in its thread says where it went (case B).
//! - While the Pool has a main elsewhere, start creates no local main bot.
//!
//! Member bots (case C) are imported into the record once a Pool has two machines, keyed by
//! (machine, bot id); a name another member already shows is renamed `<name> (<machine>)` here
//! too (the record picks the name, see goat2-control `state::pool`).
//!
//! A worker or headless machine (`GOAT2_POOL_ROLE=worker`, remembered in the journal) never
//! claims the main and never creates a local main bot; a main bot it already has is removed or
//! archived by the same rules at its first run (case D).
//!
//! Before its first Pool entry the machine records in the control record that it applies them;
//! the record refuses Pool entries while any voter has not (goat2-control `state::pool`), and the
//! join retries later with nothing changed here.
//!
//! On by default; `GOAT2_POOL=0` ([`POOL_SWITCH_ENV`]) turns it off, and then nothing here runs
//! and no file is written. On, the join runs only while this machine's control record is active
//! (a machine without one is unchanged), and the brain keeper ([`super::pool_brain`]) runs beside
//! it.
//!
//! A worker that does not hold the Pool's main bot also says so in the record
//! (`pool/worker/<machine>`), so the record never gives it the brain (W2-Pool-2).
//!
//! While the Pool's main is not decided, a machine that formed the record alone (its founder,
//! goat2-control `POOL_FOUNDER_KEY`) decides first: a claim from any other machine waits, and
//! that machine's main bot stays as it is, until the founder has claimed or said it holds none.
//!
//! Crash safety: every decision is written to `<dataDir>/pool/join.json` (atomic rename, fsync)
//! before the change it decides, every change is idempotent, and the record's answers are the same
//! on a retry. A run cut off at any point therefore finishes the same way on the next start, with
//! no conversation lost, no second main bot and no duplicate member entry.

use std::collections::BTreeMap;
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    BotId, BotProfile, BotRole, LogEvent, NotificationSource, NotifyKind, ThreadId, UserNotified,
};
use goat2_control::ControlNode;
use goat2_control::state::{Command, Response};
use serde::{Deserialize, Serialize};

use super::registry;
use crate::bot::HostBots as _;
use crate::core::Host;

#[path = "pool_auto.rs"]
mod auto;
pub(crate) use auto::{applied_main, automatic};
pub use auto::{mapped_main, reconcile_auto};

/// Env that starts a machine as a Pool worker (`worker` / `headless`) or a desktop (`desktop`).
pub const POOL_ROLE_ENV: &str = "GOAT2_POOL_ROLE";

const JOURNAL_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoolRole {
    #[default]
    Desktop,
    /// A worker or headless machine: no main bot of its own.
    Worker,
}

/// The Pool's main bot as the record answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MainRef {
    pub bot_id: String,
    pub machine: String,
}

/// What happens to this machine's own main bot. `Discard` and `Archive` are decisions written
/// before their change; the next run finishes them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "step",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LocalMain {
    #[default]
    Undecided,
    /// This machine's main bot is the Pool's main.
    Kept,
    Discard {
        bot_id: BotId,
    },
    Archive {
        bot_id: BotId,
        name: String,
        noticed: bool,
    },
    Discarded {
        bot_id: BotId,
    },
    Archived {
        bot_id: BotId,
        name: String,
    },
    /// The Pool's main is elsewhere and this machine had no main bot.
    Absent,
}

/// A member bot's import: the Pool's name for it, and whether this machine took that name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberImport {
    pub pool_name: String,
    /// The bot's name when it was imported: the rename applies only while it still has it.
    pub source_name: String,
    pub renamed: bool,
}

/// `<dataDir>/pool/join.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinJournal {
    #[serde(default)]
    pub v: u32,
    #[serde(default)]
    pub role: PoolRole,
    /// This machine's id in the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<MainRef>,
    #[serde(default)]
    pub local_main: LocalMain,
    /// Member bots imported, by local bot id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: BTreeMap<String, MemberImport>,
    /// Written before this machine's first Pool entry: from then on it is in a Pool, its main bot
    /// writes only under the brain ([`super::pool_brain`]) even before the claim's answer is saved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enrolled: bool,
}

impl JoinJournal {
    /// The Pool's main bot is on another machine.
    pub fn main_elsewhere(&self) -> bool {
        self.main
            .as_ref()
            .is_some_and(|m| Some(&m.machine) != self.machine.as_ref())
    }
}

pub fn journal_path(data_dir: &Path) -> PathBuf {
    data_dir.join("pool").join("join.json")
}

/// The journal; a missing file is an empty one (a machine that never joined a Pool).
pub fn read_journal(data_dir: &Path) -> std::io::Result<JoinJournal> {
    match std::fs::read(journal_path(data_dir)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(JoinJournal::default()),
        Err(e) => Err(e),
    }
}

/// Writes the journal durably: a synced temporary file renamed over the old one, then the folder
/// synced, so a crash leaves either the old or the new journal.
pub fn write_journal(data_dir: &Path, journal: &JoinJournal) -> std::io::Result<()> {
    let path = journal_path(data_dir);
    let dir = data_dir.join("pool");
    std::fs::create_dir_all(&dir)?;
    let mut journal = journal.clone();
    journal.v = JOURNAL_VERSION;
    let bytes = serde_json::to_vec_pretty(&journal).map_err(std::io::Error::other)?;
    let tmp = dir.join(format!("join.{}.json.tmp", crate::util::new_id("w")));
    let written = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, &path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written?;
    if let Ok(folder) = std::fs::File::open(dir) {
        let _ = folder.sync_all();
    }
    Ok(())
}

/// `GOAT2_POOL_ROLE`: `worker` / `headless` or `desktop`; anything else is not a role.
pub fn parse_role(raw: &str) -> Option<PoolRole> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "worker" | "headless" => Some(PoolRole::Worker),
        "desktop" => Some(PoolRole::Desktop),
        _ => None,
    }
}

/// Remembers the role `GOAT2_POOL_ROLE` gives (if any) in the journal, so a restart without it
/// stays what it joined as.
pub(crate) fn remember_role(data_dir: &Path, role: Option<PoolRole>) -> std::io::Result<()> {
    let Some(role) = role else {
        return Ok(());
    };
    let mut journal = read_journal(data_dir)?;
    if journal.role != role {
        journal.role = role;
        write_journal(data_dir, &journal)?;
    }
    Ok(())
}

/// [`remember_role`] for the role in [`POOL_ROLE_ENV`] (host start).
pub(crate) fn remember_role_from_env(host: &Host) {
    if !switch(host) {
        return;
    }
    let role = match host.bot_services().pool_role.get() {
        Some(pinned) => *pinned,
        None => std::env::var(POOL_ROLE_ENV)
            .ok()
            .as_deref()
            .and_then(parse_role),
    };
    if let Err(err) = remember_role(&host.options().data_dir, role) {
        tracing::warn!(target: "goat2_host_core::bot::pool", %err, "pool role not remembered");
    }
}

/// Why start must not create a local main bot on a machine that has none, if it must not.
pub(crate) fn blocks_local_main(host: &Host) -> Option<&'static str> {
    let data_dir = &host.options().data_dir;
    if automatic(host)
        && host.control_plane().node().is_none_or(|node| {
            node.try_read(|s| s.hub.is_some() || s.pool.main.is_some())
                .unwrap_or(true)
                || node.metrics_view().role != Some(goat2_control::status::MemberRole::Voter)
        })
    {
        return Some("the automatic Pool owns main bot creation");
    }
    if suppresses_local_main(data_dir) {
        return Some("a Pool worker, or the Pool's main bot is on another machine");
    }
    // An archived former main bot still has the main bot's id: never written over.
    data_dir
        .join("bots")
        .join("goat.json")
        .exists()
        .then_some("the main bot's id belongs to an archived bot")
}

/// Whether start must not create a local main bot: a worker, a machine whose Pool main is
/// elsewhere, or a journal that cannot be read (it may say either, so no main bot is made until it
/// is fixed, as an unreadable bot profile).
pub(crate) fn suppresses_local_main(data_dir: &Path) -> bool {
    match read_journal(data_dir) {
        Ok(j) => j.role == PoolRole::Worker || j.main_elsewhere(),
        Err(err) => {
            tracing::error!(target: "goat2_host_core::bot::pool", %err, "pool/join.json cannot be read; no main bot is created until it is fixed");
            true
        }
    }
}

/// The control record as the join sees it.
pub trait PoolRecord: Send + Sync {
    /// Commits `cmd` through the leader and answers the record's response.
    fn propose(&self, cmd: Command) -> impl Future<Output = Result<Response, String>> + Send;
    /// The Pool's main bot in this replica (may lag the leader).
    fn main(&self) -> impl Future<Output = Option<MainRef>> + Send;
    /// Records that this machine applies Pool entries (the record writes none while a voter
    /// has not).
    fn prepare(&self) -> impl Future<Output = Result<(), String>> + Send;
    /// Records that node `node`'s machine holds no main bot (format-1, idempotent).
    fn declare_no_main(&self, node: u64) -> impl Future<Output = Result<(), String>> + Send;
    /// Records that `machine` is a worker, never a brain candidate (format-1, idempotent).
    fn declare_worker(&self, machine: &str) -> impl Future<Output = Result<(), String>> + Send;
}

/// The host's control node.
pub struct NodeRecord(pub Arc<ControlNode>);

impl PoolRecord for NodeRecord {
    async fn declare_worker(&self, machine: &str) -> Result<(), String> {
        let cmd = Command::DesiredSet {
            key: goat2_control::state::pool_worker_key(machine),
            spec_json: "1".into(),
            expected: None,
        };
        match self.0.propose_or_forward(cmd).await {
            Ok((_, Response::Desired { .. } | Response::DesiredConflict { .. })) => Ok(()),
            Ok((_, other)) => Err(format!("worker not recorded: {other:?}")),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn declare_no_main(&self, node: u64) -> Result<(), String> {
        let cmd = Command::DesiredSet {
            key: goat2_control::state::pool_no_main_key(node),
            spec_json: "1".into(),
            expected: None,
        };
        match self.0.propose_or_forward(cmd).await {
            Ok((_, Response::Desired { .. } | Response::DesiredConflict { .. })) => Ok(()),
            Ok((_, other)) => Err(format!("no-main not recorded: {other:?}")),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn prepare(&self) -> Result<(), String> {
        self.0
            .record_entry_format()
            .await
            .map_err(|e| e.to_string())
    }

    async fn propose(&self, cmd: Command) -> Result<Response, String> {
        self.0
            .propose_or_forward(cmd)
            .await
            .map(|(_, r)| r)
            .map_err(|e| e.to_string())
    }

    async fn main(&self) -> Option<MainRef> {
        self.0
            .read(|s| {
                s.pool.main.as_ref().map(|m| MainRef {
                    bot_id: m.bot_id.clone(),
                    machine: m.machine.clone(),
                })
            })
            .await
    }
}

/// This machine in the record.
#[derive(Debug, Clone)]
pub struct JoinCtx {
    pub machine: String,
    /// This machine's node in the record.
    pub node: u64,
    /// The machine's name, the suffix of a renamed or archived bot.
    pub label: String,
    /// The record has more than one machine.
    pub pooled: bool,
}

/// Points right after a durable step, where tests cut a run off as a crash would.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Point {
    Claimed,
    Decided,
    Demoted,
    ArchivedBeforeDelete,
    Noticed,
    MemberProposed,
    MemberRenamed,
}

/// What a run did, for logs and tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JoinReport {
    pub local_main: LocalMain,
    pub renamed: Vec<(BotId, String)>,
}

fn crashed(point: Point) -> String {
    format!("join cut off after {point:?}")
}

/// One join run (production: no crash points).
pub async fn reconcile(
    host: &Host,
    record: &impl PoolRecord,
    ctx: &JoinCtx,
) -> Result<JoinReport, String> {
    reconcile_with(host, record, ctx, &|_| false).await
}

/// [`reconcile`], ending early (as a crash) after the first point `crash` names.
pub(crate) async fn reconcile_with(
    host: &Host,
    record: &impl PoolRecord,
    ctx: &JoinCtx,
    crash: &(dyn Fn(Point) -> bool + Sync),
) -> Result<JoinReport, String> {
    if automatic(host) {
        reconcile_auto(host).await?;
        return Ok(JoinReport {
            local_main: read_journal(&host.options().data_dir)
                .map_err(|e| e.to_string())?
                .local_main,
            renamed: Vec::new(),
        });
    }
    let report = join_run(host, record, ctx, crash).await;
    // Finished or cut off: clients learn where the Pool's main bot is as soon as the journal says.
    super::pool_view::refresh(host);
    report
}

async fn join_run(
    host: &Host,
    record: &impl PoolRecord,
    ctx: &JoinCtx,
    crash: &(dyn Fn(Point) -> bool + Sync),
) -> Result<JoinReport, String> {
    let _one_run = host.bot_services().pool_join.lock().await;
    let data_dir = host.options().data_dir.clone();
    let mut j = read_journal(&data_dir).map_err(|e| e.to_string())?;
    if j.machine.as_deref() != Some(ctx.machine.as_str()) || !j.enrolled {
        j.machine = Some(ctx.machine.clone());
        j.enrolled = true;
        save(&data_dir, &j)?;
    }
    record.prepare().await?;
    decide_main(host, record, ctx, &mut j, crash).await?;
    finish_main(host, ctx, &mut j, crash).await?;
    let renamed = if ctx.pooled {
        import_members(host, record, ctx, &mut j, crash).await?
    } else {
        Vec::new()
    };
    Ok(JoinReport {
        local_main: j.local_main.clone(),
        renamed,
    })
}

fn save(data_dir: &Path, j: &JoinJournal) -> Result<(), String> {
    write_journal(data_dir, j).map_err(|e| format!("pool/join.json not written: {e}"))
}

fn local_main_bot(host: &Host) -> Option<BotProfile> {
    host.bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
}

/// Claims the main (a desktop with a main bot) or reads it (a worker, or no main bot), and
/// writes what happens to the local main bot before anything changes.
async fn decide_main(
    host: &Host,
    record: &impl PoolRecord,
    ctx: &JoinCtx,
    j: &mut JoinJournal,
    crash: &(dyn Fn(Point) -> bool + Sync),
) -> Result<(), String> {
    // A worker that does not hold the Pool's main bot is never the brain: said on every run, so a
    // machine that became a worker after its first join is recorded too.
    if j.role == PoolRole::Worker
        && j.local_main != LocalMain::Kept
        && record.main().await.is_none_or(|m| m.machine != ctx.machine)
    {
        record.declare_worker(&ctx.machine).await?;
    }
    // Kept is checked again: the machine may since have joined another record whose main is
    // elsewhere. Decisions in progress and finished outcomes stay.
    if !matches!(j.local_main, LocalMain::Undecided | LocalMain::Kept) {
        return Ok(());
    }
    let data_dir = host.options().data_dir.clone();
    let local = local_main_bot(host);
    let current = record.main().await;
    // A machine that holds the Pool's main keeps it whatever its role now says: the main moves
    // only by a fenced hand-over (W2-Pool-2), never by archiving the one the record names.
    let holds = j.local_main == LocalMain::Kept
        || current.as_ref().is_some_and(|m| m.machine == ctx.machine);
    if holds && j.role == PoolRole::Worker {
        tracing::warn!(target: "goat2_host_core::bot::pool", "pool: this machine holds the Pool's main bot; it keeps it as a worker");
    }
    let claimant = match &local {
        Some(main) if j.role == PoolRole::Desktop || holds => Some(main),
        _ => None,
    };
    if claimant.is_none() {
        // A worker, or a machine without a main bot, says so: as founder it holds up no claim.
        record.declare_no_main(ctx.node).await?;
    }
    let winner = match claimant {
        Some(main) => {
            let answer = record
                .propose(Command::PoolMainClaim {
                    bot_id: main.bot_id.to_string(),
                    machine: ctx.machine.clone(),
                    node: ctx.node,
                })
                .await?;
            match answer {
                Response::PoolMain {
                    bot_id,
                    machine,
                    won,
                    ..
                } => {
                    let winner = MainRef { bot_id, machine };
                    if won {
                        j.main = Some(winner);
                        j.local_main = LocalMain::Kept;
                        save(&data_dir, j)?;
                        if crash(Point::Claimed) {
                            return Err(crashed(Point::Claimed));
                        }
                        return Ok(());
                    }
                    Some(winner)
                }
                Response::PoolMainWait { founder } => {
                    // Nothing decided: this machine's main bot stays as it is until the founder
                    // has claimed (or said it holds none).
                    return Err(format!(
                        "waiting for the Pool's founder (node {founder}) to decide the main bot"
                    ));
                }
                Response::Unsupported => {
                    return Err("the control record's leader does not run Pool commands yet".into());
                }
                other => return Err(format!("unexpected answer to a main claim: {other:?}")),
            }
        }
        None => match current {
            Some(m) if m.machine != ctx.machine => Some(m),
            // A worker never holds the main: its own main bot goes whatever the record says.
            _ if j.role == PoolRole::Worker && local.is_some() => None,
            // No main yet, or (after a restore) this machine's: nothing to decide.
            _ => return Ok(()),
        },
    };
    if let Some(winner) = winner {
        j.main = Some(winner);
    }
    save(&data_dir, j)?;
    if crash(Point::Claimed) {
        return Err(crashed(Point::Claimed));
    }
    j.local_main = match local {
        None => LocalMain::Absent,
        Some(main) if is_empty_main(host, &main).await? => LocalMain::Discard {
            bot_id: main.bot_id,
        },
        Some(main) => LocalMain::Archive {
            name: archive_name_for(&main, &ctx.label),
            bot_id: main.bot_id,
            noticed: false,
        },
    };
    save(&data_dir, j)?;
    if crash(Point::Decided) {
        return Err(crashed(Point::Decided));
    }
    Ok(())
}

/// The archived main bot's name.
pub(crate) fn archive_name(name: &str, label: &str) -> String {
    format!("{} archive ({})", name.trim(), label.trim())
}

/// [`archive_name`] for a main bot; a bot this join already demoted keeps the name it gave it.
fn archive_name_for(bot: &BotProfile, label: &str) -> String {
    if bot.role == BotRole::Main {
        archive_name(&bot.name, label)
    } else {
        bot.name.clone()
    }
}

/// The notice written into an archived main bot's thread.
pub(crate) fn archive_notice(name: &str) -> String {
    format!(
        "This machine joined a Pool whose main bot runs on another machine: this main bot is archived as \"{name}\" with its conversation and notes (Bots > Archived)."
    )
}

/// A main bot with nothing of the person's in it: none of its chats (its session thread and every
/// chat tab, open or closed, all of which [super::commands::delete_bot] removes) holds an input,
/// run, item, request or notice (only creation, settings and provider changes), and it has no
/// notes, instructions or scheduled task on any of its chats. Anything unreadable or missing
/// counts as not empty, so such a bot is archived, never deleted.
async fn is_empty_main(host: &Host, bot: &BotProfile) -> Result<bool, String> {
    if bot.instructions.is_some() || has_notes(&host.options().data_dir, &bot.bot_id) {
        return Ok(false);
    }
    let chats: Vec<ThreadId> = std::iter::once(bot.session_thread_id.clone())
        .chain(bot.chat_tabs.iter().map(|t| t.thread_id.clone()))
        .collect();
    let bound = host
        .scheduled_tasks()
        .list_tasks(None)
        .map_err(|e| e.to_string())?
        .into_iter()
        .any(|t| {
            t.bound_thread_id
                .as_deref()
                .is_some_and(|b| chats.iter().any(|c| c.as_str() == b))
        });
    if bound {
        return Ok(false);
    }
    for chat in chats {
        if !is_empty_chat(host, chat).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One chat of a main bot with nothing of the person's in it ([is_empty_main]).
async fn is_empty_chat(host: &Host, thread: ThreadId) -> Result<bool, String> {
    if host.store().card(&thread).is_none() {
        return Ok(false);
    }
    let store = host.store().clone();
    let lines = tokio::task::spawn_blocking(move || store.read_after(&thread, 0))
        .await
        .map_err(|e| e.to_string())?;
    let Ok(lines) = lines else {
        return Ok(false);
    };
    Ok(lines.iter().all(|l| {
        matches!(
            l.event,
            LogEvent::ThreadCreated(_) | LogEvent::ThreadChanged(_) | LogEvent::ProviderSwitched(_)
        )
    }))
}

/// Any notes file of the bot with text in it (the canonical one and the legacy one).
fn has_notes(data_dir: &Path, bot_id: &BotId) -> bool {
    let canonical_dir = data_dir.join("memory").join("bots").join(bot_id.as_str());
    let legacy = super::notes::legacy_notes_path(data_dir, bot_id.as_str());
    let file_has_text = |p: &Path| {
        std::fs::read(p).map_or_else(
            |e| e.kind() != std::io::ErrorKind::NotFound,
            |b| !String::from_utf8_lossy(&b).trim().is_empty(),
        )
    };
    if file_has_text(&legacy) {
        return true;
    }
    match std::fs::read_dir(&canonical_dir) {
        Ok(entries) => entries.flatten().any(|e| file_has_text(&e.path())),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Finishes a decided discard or archive. Each step checks what is already done.
async fn finish_main(
    host: &Host,
    ctx: &JoinCtx,
    j: &mut JoinJournal,
    crash: &(dyn Fn(Point) -> bool + Sync),
) -> Result<(), String> {
    let data_dir = host.options().data_dir.clone();
    if let LocalMain::Discard { bot_id } = j.local_main.clone() {
        let Some(bot) = host.bot(&bot_id) else {
            j.local_main = LocalMain::Discarded { bot_id };
            return save(&data_dir, j);
        };
        // Checked again right before anything changes, and again once archived (no new input
        // can land after that): a message that came in since the decision makes it an archive.
        if !is_empty_main(host, &bot).await? {
            j.local_main = LocalMain::Archive {
                name: archive_name_for(&bot, &ctx.label),
                bot_id,
                noticed: false,
            };
            save(&data_dir, j)?;
        } else {
            // Named as an archive already, in case a message lands before the delete.
            demote(host, &bot_id, &archive_name(&bot.name, &ctx.label))?;
            if crash(Point::Demoted) {
                return Err(crashed(Point::Demoted));
            }
            super::commands::archive_bot(host, &bot_id)
                .await
                .map_err(|e| e.message)?;
            if crash(Point::ArchivedBeforeDelete) {
                return Err(crashed(Point::ArchivedBeforeDelete));
            }
            let bot = host.bot(&bot_id).ok_or("archived main bot vanished")?;
            if is_empty_main(host, &bot).await? {
                super::commands::delete_bot(host, &bot_id)
                    .await
                    .map_err(|e| e.message)?;
                j.local_main = LocalMain::Discarded { bot_id };
                return save(&data_dir, j);
            }
            j.local_main = LocalMain::Archive {
                name: archive_name_for(&bot, &ctx.label),
                bot_id,
                noticed: false,
            };
            save(&data_dir, j)?;
        }
    }
    if let LocalMain::Archive {
        bot_id,
        name,
        noticed,
    } = j.local_main.clone()
    {
        if host.bot(&bot_id).is_none() {
            // Removed by the person after it was archived.
            j.local_main = LocalMain::Archived { bot_id, name };
            return save(&data_dir, j);
        }
        demote(host, &bot_id, &name)?;
        if crash(Point::Demoted) {
            return Err(crashed(Point::Demoted));
        }
        if !noticed {
            write_notice_once(host, &bot_id, &archive_notice(&name)).await?;
            j.local_main = LocalMain::Archive {
                bot_id: bot_id.clone(),
                name: name.clone(),
                noticed: true,
            };
            save(&data_dir, j)?;
            if crash(Point::Noticed) {
                return Err(crashed(Point::Noticed));
            }
        }
        super::commands::archive_bot(host, &bot_id)
            .await
            .map_err(|e| e.message)?;
        tracing::info!(target: "goat2_host_core::bot::pool", bot = %bot_id, %name, "pool join: this machine's main bot is archived");
        j.local_main = LocalMain::Archived { bot_id, name };
        save(&data_dir, j)?;
    }
    Ok(())
}

/// The main bot becomes a member named `name`, once: a bot that is already a member is left as
/// the person may since have changed it.
fn demote(host: &Host, bot_id: &BotId, name: &str) -> Result<(), String> {
    registry::update_bot_if(host, bot_id, |b| {
        if b.role != BotRole::Main {
            return false;
        }
        b.role = BotRole::Member;
        b.name = name.to_owned();
        true
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Appends the notice to the bot's thread unless a run cut off after writing it already did.
async fn write_notice_once(host: &Host, bot_id: &BotId, text: &str) -> Result<(), String> {
    let bot = host.bot(bot_id).ok_or("archived main bot vanished")?;
    let thread = bot.session_thread_id.clone();
    if host.store().card(&thread).is_none() {
        tracing::warn!(target: "goat2_host_core::bot::pool", bot = %bot_id, "pool join: the archived main bot has no thread for its notice");
        return Ok(());
    }
    let store = host.store().clone();
    let read = thread.clone();
    let lines = tokio::task::spawn_blocking(move || store.read_after(&read, 0))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let written = lines
        .iter()
        .any(|l| matches!(&l.event, LogEvent::UserNotified(n) if n.text == text));
    if written {
        return Ok(());
    }
    host.append(
        &thread,
        vec![LogEvent::UserNotified(UserNotified {
            stall: None,
            run_id: None,
            kind: NotifyKind::Result,
            text: text.to_owned(),
            source: Some(NotificationSource::Fixed),
        })],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Imports every active member bot once and takes the Pool's name for it.
async fn import_members(
    host: &Host,
    record: &impl PoolRecord,
    ctx: &JoinCtx,
    j: &mut JoinJournal,
    crash: &(dyn Fn(Point) -> bool + Sync),
) -> Result<Vec<(BotId, String)>, String> {
    let data_dir = host.options().data_dir.clone();
    let mut renamed = Vec::new();
    let members: Vec<BotProfile> = host
        .bots_snapshot()
        .into_iter()
        .filter(|b| b.role == BotRole::Member && b.archived_at.is_none())
        .collect();
    for bot in members {
        let key = bot.bot_id.to_string();
        let (pool_name, source) = match j.members.get(&key) {
            Some(done) if done.renamed => continue,
            Some(pending) => (pending.pool_name.clone(), pending.source_name.clone()),
            None => {
                // The record refuses longer fields before they commit; skip the bot, not the run.
                let fields = [
                    bot.name.as_str(),
                    ctx.label.as_str(),
                    ctx.machine.as_str(),
                    &key,
                ];
                if fields
                    .iter()
                    .any(|f| f.len() > goat2_control::MAX_METADATA_STRING_BYTES)
                {
                    tracing::warn!(target: "goat2_host_core::bot::pool", bot = %bot.bot_id, "pool join: a name too long to import");
                    continue;
                }
                let answer = record
                    .propose(Command::PoolMemberImport {
                        machine: ctx.machine.clone(),
                        machine_label: ctx.label.clone(),
                        bot_id: key.clone(),
                        name: bot.name.clone(),
                    })
                    .await?;
                // The record's entry keeps the name it was imported under: a retry after a run cut
                // off before its journal write may send a name the person gave since, and only
                // the first name is renamed.
                let (name, source) = match answer {
                    Response::PoolMember {
                        name, source_name, ..
                    } => (name, source_name.unwrap_or_else(|| bot.name.clone())),
                    Response::Unsupported => {
                        return Err(
                            "the control record's leader does not run Pool commands yet".into()
                        );
                    }
                    other => {
                        tracing::warn!(target: "goat2_host_core::bot::pool", bot = %bot.bot_id, ?other, "pool join: member bot not imported");
                        continue;
                    }
                };
                j.members.insert(
                    key.clone(),
                    MemberImport {
                        pool_name: name.clone(),
                        source_name: source.clone(),
                        renamed: false,
                    },
                );
                save(&data_dir, j)?;
                if crash(Point::MemberProposed) {
                    return Err(crashed(Point::MemberProposed));
                }
                (name, source)
            }
        };
        if pool_name != source {
            let source = source.clone();
            let target = pool_name.clone();
            let changed = registry::update_bot_if(host, &bot.bot_id, |b| {
                // Only the name it was imported under: a later rename by the person stays.
                if b.name == source {
                    b.name = target;
                    true
                } else {
                    false
                }
            })
            .map_err(|e| e.to_string())?;
            if changed.is_some_and(|b| b.name == pool_name) {
                renamed.push((bot.bot_id.clone(), pool_name.clone()));
            }
        }
        if crash(Point::MemberRenamed) {
            return Err(crashed(Point::MemberRenamed));
        }
        j.members.insert(
            key,
            MemberImport {
                pool_name,
                source_name: source,
                renamed: true,
            },
        );
        save(&data_dir, j)?;
    }
    Ok(renamed)
}

/// Hook (host start): runs the join whenever this machine's control record is active, at start
/// and on each membership change, retrying failures with a growing pause.
pub(crate) fn start(host: &Host) {
    start_with(host, switch(host));
}

/// Env that turns the Pool join and brain off (`0` / `false` / `off`), the control node's
/// switch: on by default.
pub use goat2_control::node::POOL_SWITCH_ENV;

pub(crate) fn enabled_from_env() -> bool {
    goat2_control::node::pool_switch_from_env()
}

/// This host's Pool switch: the one a test pinned before start (`BotState::pool_switch`), else
/// [`POOL_SWITCH_ENV`] as the control node reads it.
pub(crate) fn switch(host: &Host) -> bool {
    host.bot_services()
        .pool_switch
        .get()
        .copied()
        .unwrap_or_else(enabled_from_env)
}

/// [`start`] with the switch given: off starts nothing.
pub(crate) fn start_with(host: &Host, enabled: bool) {
    host.bot_services()
        .pool_on
        .store(enabled, std::sync::atomic::Ordering::Relaxed);
    if !enabled {
        // A stand-in left active by an earlier run with the Pool on stops answering.
        super::pool_sync::retire_when_off(host);
        return;
    }
    // Where the last run left the Pool's main, before this run's first answer.
    super::pool_view::refresh(host);
    super::pool_brain::start(host);
    let task = tokio::spawn(join_loop(host.clone()));
    host.track(&task);
}

/// The join task: runs the join whenever this machine's control record is active, at start and
/// on each membership change, retrying failures with a growing pause. It ends once the installed
/// control plane is disabled.
pub(crate) async fn join_loop(h: Host) {
    let mut label: Option<String> = None;
    let mut backoff = Duration::from_secs(2);
    let mut auto_backoff = Duration::from_millis(250);
    loop {
        // The server installs the control plane after host start: look often until it is
        // there, so a machine that formed a Pool claims its main bot at once.
        if h.control_plane_slot().get().is_none() {
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
        }
        let cp = h.control_plane();
        // No control record in this process, and none can start later (the slot is set once):
        // this machine is outside every Pool, so the join ends and keeps no timer.
        if cp.state() == crate::control_plane::ControlPlaneState::Disabled {
            tracing::debug!(target: "goat2_host_core::bot::pool", "pool join: no control record; nothing to join");
            return;
        }
        let node = cp.is_active().then(|| cp.node()).flatten();
        let Some(node) = node else {
            // Off (Pool not used), failed or stopped: nothing changes; look again later.
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        };
        let mut membership = cp.watch_membership();
        if cp.is_auto() {
            let wait = match reconcile_auto(&h).await {
                Ok(()) => {
                    auto_backoff = Duration::from_millis(250);
                    Duration::from_secs(3600)
                }
                Err(err) => {
                    tracing::debug!(target: "goat2_host_core::bot::pool", %err, "waiting for automatic Pool join");
                    let wait = auto_backoff;
                    auto_backoff = (auto_backoff * 2).min(Duration::from_secs(4));
                    wait
                }
            };
            let _ = tokio::time::timeout(wait, membership.changed()).await;
            continue;
        }
        let health = cp.health_snapshot().await;
        let Some(machine) = health.machine_id.clone() else {
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        };
        let label = match <Host as crate::api::WsHost>::this_machine(&h) {
            Some(m) => m.name,
            None => match &label {
                Some(l) => l.clone(),
                None => {
                    let found = tokio::task::spawn_blocking(goat2_fleet::label::machine_label)
                        .await
                        .unwrap_or_else(|_| "GOAT environment".to_owned());
                    label.insert(found).clone()
                }
            },
        };
        let ctx = JoinCtx {
            machine,
            node: node.id(),
            label,
            pooled: health.voters + health.learners >= 2,
        };
        match reconcile(&h, &NodeRecord(node), &ctx).await {
            Ok(report) => {
                backoff = Duration::from_secs(2);
                tracing::debug!(target: "goat2_host_core::bot::pool", ?report, "pool join run finished");
                // Again when the membership changes (a machine joins), and hourly.
                let _ = tokio::time::timeout(Duration::from_secs(3600), membership.changed()).await;
            }
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::bot::pool", %err, "pool join not finished; retrying");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(300));
            }
        }
    }
}

#[cfg(test)]
#[path = "pool_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pool_auto_tests.rs"]
mod auto_tests;
