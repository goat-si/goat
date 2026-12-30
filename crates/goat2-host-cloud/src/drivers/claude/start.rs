//! Starting a Claude Code cloud session: the folder the program runs in, and reading its screen.

use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use goat2_contracts::CloudAgentProviderIdKnown;
use goat2_engine_api::private_fs::create_private_dir_all;
use goat2_engine_api::terminal_text::strip_ansi;
use tokio::time::Instant;

use super::terminal::Terminal;
use crate::cloud::repos::Repository;
use crate::cloud::urls::session_id_of;
use crate::drivers::DriverError;
use crate::drivers::shared::cli;

/// How long a start waits for another one of the same account.
const BUSY: Duration = Duration::from_secs(2);
/// The program goes on this long after it showed the session, so that it sends what belongs to the start.
const SETTLE: Duration = Duration::from_secs(1);
/// The most of the screen's text that is kept.
const MAX_SCREEN: usize = 512 * 1024;
/// The program drops keys while it draws. Without output for this long it waits for one.
const QUIET: Duration = Duration::from_millis(400);

const PAGE: &str = "https://claude.ai/code/";

/// Messages that mean nothing was started, without spaces, and what a person is told.
const NOTHING_STARTED: [(&str, &str); 7] = [
    (
        "Cloudsessionsneedaclaude.aisign-in",
        "Claude is not signed in to a claude.ai account here. Sign the account in and try again.",
    ),
    (
        "Cloudsessionsaren'tavailablewith",
        "Claude cloud sessions need a claude.ai account. This account signs in another way.",
    ),
    (
        "Unabletogetorganization",
        "Claude is not signed in to a claude.ai account here. Sign the account in and try again.",
    ),
    (
        "Cloudsessionsaredisabledbyyourorganization",
        "Cloud sessions are turned off by the account's organization.",
    ),
    (
        "Couldn'tverifyyourorganization'spolicyforcloudsessions",
        "Claude could not check the organization's policy for cloud sessions. Try again.",
    ),
    (
        "error:unknownoption",
        "This version of Claude Code cannot start cloud sessions from GOAT. Update it.",
    ),
    (
        "Choosethetextstyle",
        "Claude Code was never set up for this account. Open claude once in a terminal with this account, finish its first steps and try again.",
    ),
];

/// The one folder an account's starts run in, held by one start at a time, also across GOAT apps. The program remembers that
/// a folder is trusted, so a new one for every start would fill the account's settings.
pub(super) struct Folder {
    path: PathBuf,
    /// Locked until dropped.
    _lock: File,
}

impl Folder {
    /// home is where the account's Claude keeps its settings. It names the folder and is not written anywhere.
    pub(super) async fn hold(base: &Path, home: &str) -> Result<Self, DriverError> {
        let failed = |_: io::Error| cli::not_prepared();
        create_private_dir_all(base).map_err(failed)?;
        let name = format!("claude-{:016x}", fnv(home));
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(base.join(format!("{name}.lock")))
            .map_err(failed)?;
        let until = Instant::now() + BUSY;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < until => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(DriverError::Refused(
                        "Another Claude cloud session is being started with this account. Try again in a moment.".into(),
                    ));
                }
                Err(TryLockError::Error(error)) => return Err(failed(error)),
            }
        }
        let path = base.join(name);
        Ok(Self { path, _lock: lock })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Makes the folder anew with nothing but the empty repository. A link in its place is removed and never followed.
    pub(super) fn fill(&self, repo: &Repository, branch: Option<&str>) -> io::Result<()> {
        match std::fs::symlink_metadata(&self.path) {
            Ok(found) if found.is_dir() => std::fs::remove_dir_all(&self.path)?,
            Ok(_) => std::fs::remove_file(&self.path)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        create_private_dir_all(&self.path)?;
        cli::write_repository(&self.path, repo, branch)
    }
}

/// A stable short name for a path (FNV-1a).
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Text without spaces and line ends: the program places words by moving the cursor.
fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect()
}

/// The first session on the screen that the task does not name itself. The address has to be complete.
fn session_on(screen: &str, task: &str) -> Option<String> {
    screen.match_indices(PAGE).find_map(|(at, _)| {
        let rest = &screen[at + PAGE.len()..];
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?;
        let id = &rest[..end];
        let id = session_id_of(CloudAgentProviderIdKnown::Claude, &format!("{PAGE}{id}")).ok()?;
        (!task.contains(&id)).then_some(id)
    })
}

/// A known message that nothing was started. One that the task contains too may only be the task on the screen.
fn nothing_started(squashed: &str, task: &str) -> Option<&'static str> {
    let task = squash(task);
    (NOTHING_STARTED.iter())
        .find(|(shown, _)| squashed.contains(shown) && !task.contains(shown))
        .map(|(_, told)| *told)
}

fn unknown() -> DriverError {
    DriverError::Unconfirmed("Claude Code did not show whether the session started.".into())
}

/// What the program showed since the last question was answered.
#[derive(Default)]
struct Screen {
    bytes: Vec<u8>,
}

impl Screen {
    fn add(&mut self, part: &[u8]) {
        self.bytes.extend_from_slice(part);
        if self.bytes.len() > MAX_SCREEN {
            self.bytes.drain(..self.bytes.len() - MAX_SCREEN);
        }
    }
    fn text(&self) -> String {
        // The program places words by moving the cursor, so every such step ends a word.
        strip_ansi(&String::from_utf8_lossy(&self.bytes).replace('\x1b', " \x1b"))
    }
}

/// Runs the program until it shows its session. The folder is free again once the program is gone.
pub(super) async fn run(
    command: Command,
    folder: Folder,
    task: &str,
    until: Instant,
) -> Result<String, DriverError> {
    let mut terminal = Terminal::start(command).map_err(|_| cli::missing("Claude Code"))?;
    let read = tokio::time::timeout_at(until, read(&mut terminal, folder.path(), task)).await;
    if matches!(read, Ok(Ok(_))) {
        let _ =
            tokio::time::timeout(SETTLE, async { while terminal.next().await.is_some() {} }).await;
    }
    terminal.end().await;
    drop(folder);
    read.unwrap_or_else(|_| Err(unknown()))
}

async fn read(terminal: &mut Terminal, folder: &Path, task: &str) -> Result<String, DriverError> {
    let mut screen = Screen::default();
    let mut answered = false;
    while let Some(part) = terminal.next().await {
        screen.add(&part);
        let text = screen.text();
        if let Some(id) = session_on(&text, task) {
            return Ok(id);
        }
        let squashed = squash(&text);
        if let Some(told) = nothing_started(&squashed, task) {
            return Err(DriverError::Refused(told.into()));
        }
        if !answered && asks_for_trust(&squashed, folder) {
            answered = true;
            trust(terminal).await?;
            screen = Screen::default();
        }
    }
    Err(unknown())
}

/// Whether the program asks to trust exactly the folder GOAT made, with "no" chosen.
fn asks_for_trust(squashed: &str, folder: &Path) -> bool {
    let name = folder.file_name().map(|name| name.to_string_lossy());
    let ours = name.is_some_and(|name| squashed.contains(&format!("/{name}")));
    let choice = squashed
        .find("❯No,exit")
        .zip(squashed.find("Yes,Itrustthisfolder"));
    ours && squashed.contains("Trustthisfolder?") && choice.is_some_and(|(no, yes)| no < yes)
}

/// Waits until the program stopped drawing.
async fn quiet(terminal: &mut Terminal) {
    while let Ok(Some(_)) = tokio::time::timeout(QUIET, terminal.next()).await {}
}

/// Moves to "yes", waits until the program shows the move, and confirms.
async fn trust(terminal: &mut Terminal) -> Result<(), DriverError> {
    quiet(terminal).await;
    terminal.press(b"\x1b[B").map_err(|_| unknown())?;
    let mut moved = Screen::default();
    while !moved.text().contains('❯') {
        moved.add(&terminal.next().await.ok_or_else(unknown)?);
    }
    quiet(terminal).await;
    terminal.press(b"\r").map_err(|_| unknown())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "session_01HJKLMNOPQRSTUVWXYZ";

    #[test]
    fn a_session_counts_only_when_it_is_complete_and_not_from_the_task() {
        let shown = format!("View: {PAGE}{ID}?from=cli\r\n");
        assert_eq!(session_on(&shown, "Fix it").as_deref(), Some(ID));
        // The rest of the address may still come.
        assert_eq!(session_on(&format!("{PAGE}{ID}"), "Fix it"), None);
        let task = format!("Continue {PAGE}{ID} please");
        assert_eq!(session_on(&format!("> {task}\r\n"), &task), None);
        let other = "session_09ZZZZZZZZZZZZZZZZZZ";
        let both = format!("> {task}\r\n{PAGE}{other}\r\n");
        assert_eq!(session_on(&both, &task).as_deref(), Some(other));
        assert_eq!(
            session_on("https://evil.test/code/session_01HJKLMN ", ""),
            None
        );
        // The next word is placed by moving the cursor.
        let mut screen = Screen::default();
        screen.add(format!("{PAGE}{ID}\x1b[1200GOpen it").as_bytes());
        assert_eq!(session_on(&screen.text(), "").as_deref(), Some(ID));
    }

    #[test]
    fn a_message_from_the_task_is_no_refusal() {
        let error = "Error: Cloud sessions need a claude.ai sign-in. Run it";
        assert!(nothing_started(&squash(error), "Fix it").is_some());
        assert!(nothing_started(&squash(error), &format!("Explain this:\n{error}")).is_none());
        assert!(nothing_started(&squash("Error: cannot read x"), "Fix it").is_none());
    }

    #[test]
    fn only_goats_own_folder_is_trusted() {
        let asks = |path: &str| {
            let screen =
                format!("Trust this folder?\n{path}\n❯ No, exit\n  Yes, I trust this folder");
            asks_for_trust(&squash(&screen), Path::new("/base/claude-00ff"))
        };
        assert!(asks("~/.cache/goat2/cloud-start/claude-00ff"));
        assert!(!asks("~/project"));
        let chosen = "Trust this folder? /claude-00ff ❯ Yes, I trust this folder  No, exit";
        assert!(!asks_for_trust(
            &squash(chosen),
            Path::new("/base/claude-00ff")
        ));
    }
}
