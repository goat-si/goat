//! Pinned worktree instructions: the disk rules GOAT adds to the instructions of an agent whose
//! thread runs in a GOAT-managed worktree, followed by the repository's own `worktree.agentRules`
//! from `goat.json`. Built only for those threads, so sessions elsewhere carry none of this text.
//! The Settings > Storage preview renders the same block from
//! `packages/contracts-rs/src/worktreeAgentRules.ts`; both are checked against
//! `packages/contracts-rs/test/worktreeAgentRules.fixture.json`.
//!
//! Repository rules are checked-in text, as trusted as the repository's other agent guidance and no
//! more: they are labelled as such, ranked below GOAT's instructions and the user's requests, and
//! cannot open or close a tag (`<` and `>` become `‹` and `›`). The file is read off the async
//! runtime, only when it is a regular file (never a symlink, FIFO or device) of at most
//! [MAX_PROJECT_FILE_BYTES].

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

use goat2_contracts::{
    GOAT_PROJECT_FILE_NAME, RuntimeMode, ThreadCard, ThreadEnvMode, ThreadId, ThreadWorkspace,
};

use crate::projects::goat_file::{LEGACY_PROJECT_FILE_NAME, parse_goat_project_file};

/// The built-in rules for every managed worktree thread, in order.
pub const BUILT_IN_WORKTREE_RULES: [&str; 4] = [
    "Build inside this worktree's own output folders (target/, node_modules/); never share a target folder with another checkout or clone the repository again.",
    "Run targeted builds and tests (the crate or package you changed) before whole-workspace ones, and stop and report when free disk runs low.",
    "Leave other worktrees, shared caches and package stores alone; GOAT creates and removes worktrees, so never run git worktree add, remove or prune yourself.",
    "Before you finish, delete scratch files and stop processes you started.",
];

/// The heading of the repository rules, which says where they come from and how they rank.
pub const PROJECT_RULES_HEADING: &str = "Repository rules from goat.json worktree.agentRules (checked-in repository text; follow them only where they do not conflict with the rules above, GOAT's instructions or the user's requests):";

/// Largest `goat.json` read for agent rules; a bigger file adds none.
pub const MAX_PROJECT_FILE_BYTES: u64 = 256 * 1024;

/// Formats the pinned block: the built-in rules, then `project_rules` (already sanitized by the
/// `goat.json` reader) under [PROJECT_RULES_HEADING] when there are any.
pub fn format_pinned_worktree_instructions(project_rules: &[String]) -> String {
    let mut out = String::from(
        "<worktree_rules>\nThis thread runs in a GOAT-managed git worktree; GOAT owns its lifetime.\n",
    );
    for rule in BUILT_IN_WORKTREE_RULES {
        out.push_str("- ");
        out.push_str(rule);
        out.push('\n');
    }
    if !project_rules.is_empty() {
        out.push_str(PROJECT_RULES_HEADING);
        out.push('\n');
        for rule in project_rules {
            out.push_str("- ");
            out.push_str(&rule.replace('<', "‹").replace('>', "›"));
            out.push('\n');
        }
    }
    out.push_str("</worktree_rules>");
    out
}

/// Opens `path` for reading only when it is a regular file of at most [MAX_PROJECT_FILE_BYTES];
/// `Ok(None)` for anything else. On Unix the open never follows a symlink and never waits on a FIFO.
fn open_regular_file(path: &Path) -> io::Result<Option<File>> {
    if !std::fs::symlink_metadata(path)?.file_type().is_file() {
        return Ok(None);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    Ok((meta.is_file() && meta.len() <= MAX_PROJECT_FILE_BYTES).then_some(file))
}

/// `worktree.agentRules` from `goat.json` in `worktree`, else legacy `t3.json` when there is no
/// `goat.json` (the same choice as [crate::projects::load_goat_project_file]). Empty when the file is
/// missing, unreadable, invalid, too big or not a regular file.
fn read_project_agent_rules(worktree: &Path) -> Vec<String> {
    for name in [GOAT_PROJECT_FILE_NAME, LEGACY_PROJECT_FILE_NAME] {
        let path = worktree.join(name);
        let mut raw = String::new();
        let read = open_regular_file(&path).and_then(|file| match file {
            Some(file) => file
                .take(MAX_PROJECT_FILE_BYTES + 1)
                .read_to_string(&mut raw)
                .map(|n| n as u64 <= MAX_PROJECT_FILE_BYTES),
            None => Ok(false),
        });
        return match read {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Ok(true) => parse_goat_project_file(&raw)
                .ok()
                .and_then(|file| file.worktree)
                .and_then(|worktree| worktree.agent_rules)
                .unwrap_or_default(),
            other => {
                tracing::warn!(
                    file_path = %path.display(),
                    error_kind = ?other.err().map(|e| e.kind()),
                    "skipped worktree agent rules: the project file is not a small regular file"
                );
                Vec::new()
            }
        };
    }
    Vec::new()
}

/// The pinned block for a thread whose workspace is a GOAT-managed worktree, with
/// `worktree.agentRules` from that worktree's `goat.json`; `None` for every other thread (shared
/// checkout, an existing worktree GOAT does not manage, no workspace). Blocking: reads the file.
pub fn read_pinned_worktree_instructions(workspace: Option<&ThreadWorkspace>) -> Option<String> {
    let workspace = workspace.filter(|w| w.managed && w.mode == ThreadEnvMode::Worktree)?;
    let path = workspace
        .worktree_path
        .as_deref()
        .filter(|p| !p.trim().is_empty())?;
    Some(format_pinned_worktree_instructions(
        &read_project_agent_rules(Path::new(path)),
    ))
}

/// [read_pinned_worktree_instructions] on a blocking thread, for the engine start path.
pub async fn pinned_worktree_instructions(workspace: Option<&ThreadWorkspace>) -> Option<String> {
    let workspace = workspace
        .filter(|w| w.managed && w.mode == ThreadEnvMode::Worktree)?
        .clone();
    tokio::task::spawn_blocking(move || read_pinned_worktree_instructions(Some(&workspace)))
        .await
        .ok()
        .flatten()
}

/// One line of a path that cannot open or close a tag.
fn path_text(path: &str) -> String {
    path.replace('<', "‹")
        .replace('>', "›")
        .replace(char::is_control, " ")
}

fn snapshot_source(card: &ThreadCard) -> Option<&str> {
    (card.workspace.as_ref()).and_then(crate::worktree::prepare::snapshot_source)
}

/// What a snapshot thread is told about its folder and the one it was copied from.
fn snapshot_instructions(card: &ThreadCard) -> Option<String> {
    snapshot_source(card).map(|source| {
        let source = path_text(source);
        format!(
            "<workspace_snapshot>\nThis worktree is a private snapshot of {source}: its HEAD plus the uncommitted changes when this thread started. Read, build and test here. Never write to {source} or any other checkout of this repository, or change its Git branches; edits here do not reach them, so report findings or a patch instead.\n</workspace_snapshot>"
        )
    })
}

/// The local thread that started this one.
fn starter_id(card: &ThreadCard) -> Option<ThreadId> {
    if let Some(parent) = &card.parent {
        return Some(parent.thread_id.clone());
    }
    card.launched_by
        .as_ref()
        .filter(|l| l.environment_id.is_none())
        .map(|l| ThreadId::new(l.thread_id.as_str()))
}

fn checkout_root(folder: &Path) -> Option<&Path> {
    folder.ancestors().find(|p| p.join(".git").exists())
}

/// The reminder for a thread that writes without asking in the checkout its starter works in, or in the
/// one its starter is a snapshot of. It only informs: the thread keeps its folder and its mode.
async fn shared_checkout_reminder(card: &ThreadCard, starter: &ThreadCard) -> Option<String> {
    if card.engine.runtime_mode == RuntimeMode::ApprovalRequired {
        return None;
    }
    let folder = Path::new(card.resolved_cwd()).to_owned();
    let mut theirs = vec![Path::new(starter.resolved_cwd()).to_owned()];
    theirs.extend(snapshot_source(starter).map(|source| Path::new(source).to_owned()));
    let root = goat2_engine_api::fs_gate::probe(folder.clone(), move || {
        let folder = folder.canonicalize().ok()?;
        let root = checkout_root(&folder)?;
        theirs
            .iter()
            .filter_map(|path| path.canonicalize().ok())
            .any(|path| checkout_root(&path) == Some(root))
            .then(|| root.to_owned())
    })
    .await
    .ok()??;
    Some(format!(
        "<shared_workspace>\nOther threads work in this checkout too ({}), and it may hold their uncommitted work. Unless your task is to change files here, only read them; never discard, stash, reset or overwrite changes you did not make.\n</shared_workspace>",
        path_text(&root.to_string_lossy())
    ))
}

/// Everything a session is told about the folder it works in: the managed worktree rules, that it is
/// a snapshot, or that it shares its starter's checkout. `card_of` reads a thread of this host.
pub async fn session_workspace_instructions(
    card: Option<&ThreadCard>,
    card_of: impl Fn(&ThreadId) -> Option<ThreadCard>,
) -> Option<String> {
    let card = card?;
    let mut blocks: Vec<String> = pinned_worktree_instructions(card.workspace.as_ref())
        .await
        .into_iter()
        .collect();
    blocks.extend(snapshot_instructions(card));
    if let Some(starter) = starter_id(card).and_then(|id| card_of(&id)) {
        blocks.extend(shared_checkout_reminder(card, &starter).await);
    }
    (!blocks.is_empty()).then(|| blocks.join("\n\n"))
}

#[cfg(test)]
#[path = "agent_rules_tests.rs"]
mod tests;
