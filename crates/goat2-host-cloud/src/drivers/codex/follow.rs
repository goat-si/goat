//! The codex programs that run a cloud turn. A task owns each one from its start to its end, keeps what it said last, and
//! interrupts it when a person stops the turn or when the caller of a start went away before it got an answer.
//!
//! The program is the only way to stop its turn: killing it leaves the turn running at the provider. So nothing here kills a
//! program to stop a turn, and only a program that ends by itself after an interrupt counts as stopped.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use goat2_engine_api::owned_groups;
use goat2_engine_api::process::StderrTail;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdout};
use tokio::sync::{mpsc, watch};

use super::cli::{self, Scratch};
use crate::cloud::record::SessionWriter;
use crate::drivers::{DriverError, Said, SessionUpdate};

/// A longer line is not an event GOAT reads.
const MAX_LINE: usize = 8 * 1024 * 1024;
/// Bytes kept of the agent's last message, so many ended turns stay small. The dispatcher shows less than this.
const MAX_TEXT: usize = 64 * 1024;
/// Turns kept after their end, so their last answer can still be read.
const MAX_TURNS: usize = 256;
/// How long a program may stay after its turn ended or it closed its output.
const LEAVE: Duration = Duration::from_secs(10);
/// How long output is read on after its program is gone. A helper can hold it open.
const DRAIN: Duration = Duration::from_secs(1);

/// An account and one of its sessions.
type Key = (String, String);

#[derive(Default)]
struct Table {
    turns: HashMap<Key, Arc<Turn>>,
    /// Sessions with a message on its way, and its program once that was started.
    reserved: HashMap<Key, Option<Arc<Turn>>>,
}

/// One table per process, as the programs are this process's. Its lock is never held across an await.
static TABLE: LazyLock<Mutex<Table>> = LazyLock::new(Mutex::default);

fn table() -> MutexGuard<'static, Table> {
    TABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn key(account: &str, session: &str) -> Key {
    (account.to_owned(), session.to_owned())
}

/// A session that gets one message at a time. Free again when dropped.
pub(in crate::drivers) struct Reserved(Key);

/// None while another message to the session is on its way or its turn runs.
pub(in crate::drivers) fn reserve(account: &str, session: &str) -> Option<Reserved> {
    let key = key(account, session);
    let mut table = table();
    let runs = (table.turns.get(&key)).is_some_and(|turn| turn.now().end.is_none());
    if runs {
        return None;
    }
    match table.reserved.entry(key.clone()) {
        Entry::Occupied(_) => None,
        Entry::Vacant(free) => {
            free.insert(None);
            Some(Reserved(key))
        }
    }
}

/// Whether a message to the session is on its way.
pub(in crate::drivers) fn is_reserved(account: &str, session: &str) -> bool {
    table().reserved.contains_key(&key(account, session))
}

impl Reserved {
    /// Lets a stop find the message's program before its turn began.
    fn begins(&self, turn: &Arc<Turn>) {
        if let Some(pending) = table().reserved.get_mut(&self.0) {
            *pending = Some(Arc::clone(turn));
        }
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        table().reserved.remove(&self.0);
    }
}

/// How a turn ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum End {
    Completed,
    /// The program ended by itself after an interrupt and reported no trouble.
    Interrupted,
    Failed,
    /// The program is gone and did not say how the turn ended, or whether a message began one. It may still run at the
    /// provider.
    Lost,
    /// The message was refused because another turn of the session runs, which GOAT does not follow.
    Busy,
    /// The program ended before the turn began, and nothing was started.
    NotStarted(DriverError),
}

/// What a program said so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Seen {
    pub session: Option<String>,
    /// The turn began.
    pub works: bool,
    /// The agent's last message.
    pub text: Option<String>,
    pub end: Option<End>,
}

pub(super) struct Turn {
    seen: watch::Receiver<Seen>,
    interrupt: mpsc::UnboundedSender<()>,
}

impl Turn {
    pub(super) fn now(&self) -> Seen {
        self.seen.borrow().clone()
    }

    /// A message had no answer, and no turn of it was seen.
    pub(super) fn is_lost(&self) -> bool {
        let seen = self.now();
        seen.end == Some(End::Lost) && !seen.works
    }

    /// Interrupts the turn and waits for its end. None when it did not end by then. It is followed on, and can be
    /// interrupted again.
    pub(super) async fn stop(&self, until: tokio::time::Instant) -> Option<End> {
        let _ = self.interrupt.send(());
        let mut seen = self.seen.clone();
        let ended = seen.wait_for(|seen| seen.end.is_some());
        let ended = tokio::time::timeout_at(until, ended).await.ok()?.ok()?;
        ended.end.clone()
    }
}

/// The session's newest turn, also when its program was only just started.
pub(super) fn turn(account: &str, session: &str) -> Option<Arc<Turn>> {
    let (table, key) = (table(), key(account, session));
    let pending = table.reserved.get(&key).and_then(Option::as_ref);
    pending.or_else(|| table.turns.get(&key)).cloned()
}

/// As in a host that started again.
#[cfg(all(test, unix))]
pub(super) fn forget(account: &str, session: &str) {
    table().turns.remove(&key(account, session));
}

fn remember(key: Key, turn: Arc<Turn>) {
    let mut table = table();
    if table.turns.len() >= MAX_TURNS {
        table.turns.retain(|_, turn| turn.now().end.is_none());
    }
    table.turns.insert(key, turn);
}

/// Interrupts the turn unless its caller got the answer.
struct Caller(Option<mpsc::UnboundedSender<()>>);

impl Drop for Caller {
    fn drop(&mut self) {
        if let Some(interrupt) = self.0.take() {
            let _ = interrupt.send(());
        }
    }
}

/// What a program is started with.
pub(super) struct Start {
    pub command: Command,
    /// The task, on its standard input.
    pub input: String,
    /// The folder it runs in.
    pub folder: Scratch,
    pub account: String,
    /// Held until the turn of a message is known. None for a new session.
    pub reserved: Option<Reserved>,
    /// Where the turn is written down, so its answer is kept when nobody asks for it before the host ends.
    pub record: Option<SessionWriter>,
    /// The session runs without a saved environment.
    pub read_only: bool,
}

/// Starts a program and returns its session's id: for a new session once it has one, for a message once its turn began.
pub(super) async fn start(start: Start) -> Result<String, DriverError> {
    let Start {
        mut command,
        input,
        folder,
        account,
        reserved,
        record,
        read_only,
    } = start;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Err(refused) = goat2_engine_api::vault_fence::refuse_unasked() {
        return Err(DriverError::Refused(refused.to_string()));
    }
    let (mut child, mut group) = cli::spawn(command).map_err(|_| cli::missing("Codex"))?;
    // Unrecorded it would outlive a host that is killed. Dropping the child and its group ends it here.
    let recorded = owned_groups::register_child(&child).map_err(|_| cli::not_prepared())?;
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(cli::not_prepared());
    };
    tokio::spawn(async move {
        // A program that ends without reading its task says why itself.
        let _ = stdin.write_all(input.as_bytes()).await;
    });
    let is_message = reserved.is_some();
    let (say, mut seen) = watch::channel(Seen::default());
    let (interrupt, interrupts) = mpsc::unbounded_channel();
    let turn = Arc::new(Turn {
        seen: seen.clone(),
        interrupt: interrupt.clone(),
    });
    if let Some(reserved) = &reserved {
        reserved.begins(&turn);
    }
    let mut caller = Caller(Some(interrupt));
    let written = (record.clone(), Arc::clone(&turn), account.clone());
    let program = Program {
        child,
        interrupts,
        say,
        turn,
        account,
        reserved,
        record,
        heard: Vec::new(),
        interrupted: false,
        waiting: false,
        trouble: false,
    };
    tokio::spawn(async move {
        if program.follow(stdout, stderr).await {
            // The leader was waited for, so the group's id may name another one now.
            group.disarm();
        }
        drop((group, recorded, folder));
        let (record, ended, account) = written;
        write_end(record, &ended, &account, read_only).await;
    });
    let known = |seen: &Seen| {
        let began = seen.session.is_some() && (seen.works || !is_message);
        began || seen.end.is_some()
    };
    let lost = || DriverError::Unconfirmed("Codex ended without an answer.".into());
    let first = (seen.wait_for(known).await).map_err(|_| lost())?.clone();
    match first.end {
        Some(End::NotStarted(error)) => return Err(error),
        Some(End::Busy) => {
            return Err(DriverError::Refused(
                "The session works on a message GOAT does not follow, so this one was not sent. Wait for it, or stop it on the provider's page.".into(),
            ));
        }
        Some(End::Lost) if is_message && !first.works => return Err(lost()),
        _ => {}
    }
    let session = first.session.ok_or_else(lost)?;
    caller.0 = None;
    Ok(session)
}

/// Writes how a turn ended, unless it never began or another one of the session follows it by now.
async fn write_end(
    record: Option<SessionWriter>,
    ended: &Arc<Turn>,
    account: &str,
    read_only: bool,
) {
    let seen = ended.now();
    let (Some(record), Some(session), true) = (record, seen.session.as_deref(), seen.works) else {
        return;
    };
    if turn(account, session).is_some_and(|newest| Arc::ptr_eq(&newest, ended)) {
        // A start that gave up waiting never learned the id.
        let session_id = seen.session.clone();
        let update = SessionUpdate {
            session_id,
            ..super::update(seen, read_only)
        };
        record.settle_end(update).await;
    }
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    thread_id: Option<String>,
    item: Option<Item>,
}

#[derive(Deserialize)]
struct Item {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
}

struct Program {
    child: Child,
    interrupts: mpsc::UnboundedReceiver<()>,
    say: watch::Sender<Seen>,
    turn: Arc<Turn>,
    account: String,
    reserved: Option<Reserved>,
    record: Option<SessionWriter>,
    /// What the agent said and did since it was last written down.
    heard: Vec<Said>,
    /// An interrupt was sent while the program ran.
    interrupted: bool,
    /// An interrupt is due once the turn began. Before that the program may drop it.
    waiting: bool,
    /// The program reported an error, so its interrupt may not have reached the provider.
    trouble: bool,
}

impl Program {
    /// Returns whether the program was waited for.
    async fn follow(mut self, mut stdout: ChildStdout, stderr: ChildStderr) -> bool {
        let errors = Arc::new(Mutex::new(StderrTail::default()));
        let read_errors = tokio::spawn(read_errors(stderr, Arc::clone(&errors)));
        let (mut line, mut buffer) = (Vec::new(), vec![0; 16 * 1024]);
        let mut too_long = false;
        let (mut status, mut until) = (None, None);
        loop {
            // The turn is over, or the program is: what is left has to come soon.
            if until.is_none() && (status.is_some() || self.say.borrow().end.is_some()) {
                let left = if status.is_some() { DRAIN } else { LEAVE };
                until = Some(tokio::time::Instant::now() + left);
            }
            let over = async {
                match until {
                    Some(until) => tokio::time::sleep_until(until).await,
                    None => std::future::pending().await,
                }
            };
            let count = tokio::select! {
                read = stdout.read(&mut buffer) => read.unwrap_or(0),
                ended = self.child.wait(), if status.is_none() => {
                    status = Some(ended.ok());
                    until = None;
                    continue;
                }
                () = over => 0,
                Some(()) = self.interrupts.recv() => {
                    self.waiting = true;
                    self.interrupt();
                    continue;
                }
            };
            if count == 0 {
                break;
            }
            for part in buffer[..count].split_inclusive(|byte| *byte == b'\n') {
                too_long |= line.len() + part.len() > MAX_LINE;
                if too_long {
                    line.clear();
                } else {
                    line.extend_from_slice(part);
                }
                if part.ends_with(b"\n") {
                    if !too_long {
                        self.read(&line);
                    }
                    line.clear();
                    too_long = false;
                }
            }
            self.interrupt();
            self.write_heard().await;
        }
        self.read(&line);
        self.write_heard().await;
        let status = match status {
            Some(status) => status,
            None => (tokio::time::timeout(LEAVE, self.child.wait()).await)
                .ok()
                .and_then(Result::ok),
        };
        // A helper that holds the output open must not keep the turn from ending.
        let whole = matches!(tokio::time::timeout(DRAIN, read_errors).await, Ok(Ok(())));
        let errors = errors.lock().unwrap_or_else(PoisonError::into_inner).text();
        self.ended(status.and_then(|status| status.code()), &errors, whole);
        status.is_some()
    }

    async fn write_heard(&mut self) {
        let heard = std::mem::take(&mut self.heard);
        if let Some(record) = &self.record
            && !heard.is_empty()
        {
            record.hear(heard).await;
        }
    }

    /// Sends a due interrupt to the program itself. A wrapper passes it on, so its group would get it twice.
    fn interrupt(&mut self) {
        if !self.waiting || !self.say.borrow().works {
            return;
        }
        self.waiting = false;
        // A signal to a program that is gone but was not waited for would succeed too.
        #[cfg(unix)]
        if matches!(self.child.try_wait(), Ok(None))
            && let Some(pid) = self.child.id()
            && let Ok(pid) = libc::pid_t::try_from(pid)
        {
            // SAFETY: a signal to our own child. Its id is known only until it was waited for, so it names no other process.
            self.interrupted |= unsafe { libc::kill(pid, libc::SIGINT) } == 0;
        }
    }

    fn read(&mut self, line: &[u8]) {
        let Ok(event) = serde_json::from_slice::<Event>(line) else {
            return;
        };
        match event.kind.as_str() {
            "thread.started" => {
                // In the table first, so whoever learns the id finds the turn.
                if let (None, Some(session)) = (&self.reserved, &event.thread_id) {
                    remember(key(&self.account, session), Arc::clone(&self.turn));
                }
                self.say.send_modify(|seen| seen.session = event.thread_id);
            }
            "turn.started" => {
                self.replace_last();
                self.say.send_modify(|seen| seen.works = true);
                self.reserved = None;
            }
            "item.completed" => {
                let Some(item) = event.item else { return };
                match (item.kind.as_deref(), item.text) {
                    (Some("agent_message"), Some(mut text)) => {
                        text.truncate(text.floor_char_boundary(MAX_TEXT));
                        self.heard.push(Said::Agent(text.clone()));
                        self.say.send_modify(|seen| seen.text = Some(text));
                    }
                    (None | Some("agent_message" | "reasoning" | "error"), _) => {}
                    (Some(_), _) => self.heard.push(Said::Steps(1)),
                }
            }
            "turn.completed" => self.end(End::Completed),
            "turn.failed" => self.end(End::Failed),
            "error" => self.trouble = true,
            _ => {}
        }
    }

    /// Makes a message's turn the one of its session, so the turn before it answers nothing any more.
    fn replace_last(&self) {
        if let Some(reserved) = &self.reserved {
            remember(reserved.0.clone(), Arc::clone(&self.turn));
        }
    }

    fn end(&self, end: End) {
        self.say.send_modify(|seen| {
            seen.end.get_or_insert(end);
        });
    }

    /// whole: the error output was read to its end.
    fn ended(&self, code: Option<i32>, errors: &str, whole: bool) {
        let seen = self.say.borrow().clone();
        let began = seen.works || (seen.session.is_some() && self.reserved.is_none());
        // A clean interrupt leaves nothing but the note about the standard input.
        let quiet = whole
            && (errors.lines()).all(|line| {
                line.trim().is_empty() || line.starts_with("Reading additional input from stdin")
            });
        let end = if !began {
            match refusal(errors) {
                None => End::Busy,
                // A message may have arrived. Without this the turn before it would speak for the session.
                Some(DriverError::Unconfirmed(_)) if self.reserved.is_some() => End::Lost,
                Some(error) => End::NotStarted(error),
            }
        } else if self.interrupted && !self.trouble && quiet && matches!(code, Some(0 | 1)) {
            End::Interrupted
        } else {
            End::Lost
        };
        if matches!(end, End::Busy | End::Lost) {
            self.replace_last();
        }
        self.end(end);
    }
}

/// Reads into tail, so what came is there also when the end does not come.
async fn read_errors(mut from: ChildStderr, tail: Arc<Mutex<StderrTail>>) {
    let mut buffer = [0; 4096];
    while let Ok(count @ 1..) = from.read(&mut buffer).await {
        let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
        tail.push(&buffer[..count]);
    }
}

pub(super) fn busy() -> DriverError {
    DriverError::Refused(
        "The session still works on a message, so this one was not sent. Wait for it or stop it first.".into(),
    )
}

/// Why a program ended before its turn. Its own words can hold paths and addresses, so only known ones are told, in other
/// words. A start that ended for an unknown reason may have reached the provider. None: another turn of the session runs.
fn refusal(errors: &str) -> Option<DriverError> {
    let has = |parts: &[&str]| parts.iter().any(|part| errors.contains(part));
    let refused = |message: &str| DriverError::Refused(message.to_owned());
    if has(&["already has an active turn"]) {
        return None;
    }
    Some(if has(&["outcome may be unknown"]) {
        DriverError::Unconfirmed(
            "Codex Cloud did not confirm the start. A saved environment that does not exist is one reason.".into(),
        )
    } else if has(&[
        "Not logged in",
        "not logged in",
        "codex login",
        "401 Unauthorized",
    ]) {
        DriverError::AccessRefused(
            "Codex is not signed in to a ChatGPT account here. Sign the account in and try again."
                .into(),
        )
    } else if has(&["--cloud cannot", "Cloud resume uses"]) {
        refused("Codex Cloud does not take a setting of this account or of this start.")
    } else if has(&["Unsupported --effort level"]) {
        refused("This version of Codex does not take this effort level. Choose another one.")
    } else if has(&["unexpected argument", "unrecognized subcommand"]) {
        refused("This version of Codex cannot run cloud sessions. Update it.")
    } else {
        DriverError::Unconfirmed("Codex ended before it confirmed the start.".into())
    })
}
