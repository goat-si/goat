//! `goat2 thread delete-finished` (#7237): lists the finished threads below one, and with `--yes` deletes them,
//! children first. Unsaved work stays unless `--include-unsaved` names it.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;

use goat2_contracts::{
    ClientFrame, THREAD_CLEANUP_BATCH_MAX, ThreadCleanupFolder, ThreadCleanupItem,
    ThreadCleanupReason as Why, ThreadCleanupResult, ThreadCleanupState as State,
    ThreadCleanupTarget, ThreadId,
};
use serde_json::json;

use super::super::args::ThreadDeleteFinishedArgs;
use super::super::client::{COMMAND_TIMEOUT, HostClient, scrub_text};
use super::super::{CliOutcome, CliOutput, EXIT_ERROR, EXIT_OK, output};

/// Requests in a row that reach no thread before this gives up.
const IDLE_TRIES: usize = 3;

pub async fn execute_output(
    data_dir: &Path,
    args: &ThreadDeleteFinishedArgs,
    json_mode: bool,
) -> CliOutput {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(client) => client,
        Err(outcome) => return output::format_outcome(&outcome, None, json_mode),
    };
    let done = run(&mut client, args).await;
    client.send_close().await;
    match done {
        Ok(report) => report.output(json_mode),
        Err(outcome) => output::format_outcome(&outcome, None, json_mode),
    }
}

/// What was listed, or what became of it.
#[derive(Debug)]
struct Report {
    result: ThreadCleanupResult,
    /// Listed only: these would be deleted.
    would_delete: Option<Vec<ThreadId>>,
}

async fn run(
    client: &mut HostClient,
    args: &ThreadDeleteFinishedArgs,
) -> Result<Report, CliOutcome> {
    let mut listed = ask(client, args, None, None, false).await?;
    while let Some(cursor) = listed.next_cursor.take() {
        let more = ask(client, args, Some(cursor), None, false).await?;
        listed.items.extend(more.items);
        listed.next_cursor = more.next_cursor;
    }
    let chosen = choose(&listed, args.include_unsaved);
    if !args.yes {
        return Ok(Report {
            would_delete: Some(chosen.into_iter().map(|c| c.target.thread_id).collect()),
            result: listed,
        });
    }
    let mut left = chosen;
    let mut idle = 0;
    while !left.is_empty() && idle < IDLE_TRIES {
        let batch = batch(&left);
        let unsaved = left[0].unsaved;
        let answer = ask(client, args, None, Some(batch), unsaved).await?;
        let mut reached = HashSet::new();
        for item in answer.items {
            if item.state != State::NotReached {
                reached.insert(item.thread_id.clone());
            }
            if let Some(row) = listed
                .items
                .iter_mut()
                .find(|row| row.thread_id == item.thread_id)
            {
                *row = item;
            }
        }
        idle = if reached.is_empty() { idle + 1 } else { 0 };
        left.retain(|c| !reached.contains(&c.target.thread_id));
    }
    Ok(Report {
        result: listed,
        would_delete: None,
    })
}

#[derive(Debug, Clone)]
struct Chosen {
    target: ThreadCleanupTarget,
    unsaved: bool,
}

/// Rows come children first, so a kept thread keeps everything above it.
fn choose(listed: &ThreadCleanupResult, include_unsaved: bool) -> Vec<Chosen> {
    let mut staying: HashSet<&ThreadId> = HashSet::new();
    let mut chosen = Vec::new();
    for item in &listed.items {
        let unsaved = item.state == State::Unsaved;
        let goes =
            item.state == State::Deletable || (unsaved && include_unsaved && listed.recoverable);
        if goes && !staying.contains(&item.thread_id) {
            chosen.push(Chosen {
                target: ThreadCleanupTarget {
                    thread_id: item.thread_id.clone(),
                    seq: item.seq,
                },
                unsaved,
            });
        } else {
            staying.insert(&item.parent_thread_id);
        }
    }
    chosen
}

/// The next request. Threads shown as clean never share one with threads shown as unsaved: a clean one
/// that changed since is then kept.
fn batch(left: &[Chosen]) -> Vec<ThreadCleanupTarget> {
    let same = |c: &&Chosen| c.unsaved == left[0].unsaved;
    left.iter()
        .take_while(same)
        .take(THREAD_CLEANUP_BATCH_MAX)
        .map(|c| c.target.clone())
        .collect()
}

async fn ask(
    client: &mut HostClient,
    args: &ThreadDeleteFinishedArgs,
    cursor: Option<ThreadId>,
    threads: Option<Vec<ThreadCleanupTarget>>,
    include_unsaved: bool,
) -> Result<ThreadCleanupResult, CliOutcome> {
    let req_id = client.next_id("delete-finished");
    let frame = ClientFrame::DeleteFinishedThreads {
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        thread_id: ThreadId::new(&args.thread_id),
        machine: None,
        cursor,
        threads,
        include_unsaved: include_unsaved.then_some(true),
    };
    let value = client
        .send_command(&req_id, &frame, COMMAND_TIMEOUT)
        .await?;
    value
        .and_then(|value| value.thread_cleanup)
        .map(|result| *result)
        .ok_or_else(|| {
            CliOutcome::error(
                "protocol_error",
                "goat2-host answered without the list of threads",
            )
        })
}

impl Report {
    fn count(&self, state: State) -> usize {
        let items = self.result.items.iter();
        items.filter(|item| item.state == state).count()
    }

    fn output(&self, json_mode: bool) -> CliOutput {
        let unfinished = self.count(State::Failed) + self.count(State::NotReached);
        let exit_code = if unfinished > 0 { EXIT_ERROR } else { EXIT_OK };
        let stdout = if json_mode {
            let mut shown = json!({
                "status": if unfinished > 0 { "error" } else { "ok" },
                "threadId": self.result.thread_id,
                "recoverable": self.result.recoverable,
                "items": self.result.items,
            });
            if let Some(would) = &self.would_delete {
                shown["wouldDelete"] = json!(would);
            }
            crate::control::redact_value(&mut shown, &[]);
            shown.to_string()
        } else {
            scrub_text(&self.text(), &[])
        };
        CliOutput {
            stdout,
            stderr: String::new(),
            exit_code,
        }
    }

    fn text(&self) -> String {
        let mut out = String::new();
        if self.result.items.is_empty() {
            return "No threads below this one.".to_owned();
        }
        for item in &self.result.items {
            let what = match (&self.would_delete, &item.state) {
                (Some(would), _) if would.contains(&item.thread_id) => "delete ",
                (_, State::Deleted) => "deleted",
                (_, State::Failed) => "FAILED ",
                (_, State::NotReached) => "waiting",
                _ => "keep   ",
            };
            let _ = write!(out, "{what}  {}  {}", item.thread_id, one_line(&item.title));
            if let Some(why) = why(item) {
                let _ = write!(out, "  ({why})");
            }
            out.push('\n');
            if let Some(folder) = &item.folder {
                let _ = writeln!(out, "         {}", describe(folder));
            }
        }
        let after = if self.result.recoverable {
            "Deleted threads can be restored for 7 days."
        } else {
            "Deleted threads cannot be restored."
        };
        let _ = match &self.would_delete {
            Some(would) if would.is_empty() => write!(out, "Nothing to delete."),
            Some(would) => write!(
                out,
                "{} of {} would be deleted. Run again with --yes to delete them. {after}",
                would.len(),
                self.result.items.len()
            ),
            None => write!(
                out,
                "{} deleted, {} kept, {} failed. {after}",
                self.count(State::Deleted),
                self.result.items.len() - self.count(State::Deleted) - self.count(State::Failed),
                self.count(State::Failed)
            ),
        };
        out
    }
}

/// Titles are written by people and agents: no control characters reach the terminal.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn why(item: &ThreadCleanupItem) -> Option<String> {
    if let Some(message) = &item.message {
        return Some(one_line(message));
    }
    let known = match item.reason.as_ref()? {
        Why::Running => "running",
        Why::NeedsYou => "waits for your answer",
        Why::Queued => "has messages waiting",
        Why::BackgroundWork => "has background work",
        Why::NeverFinished => "has not finished a run",
        Why::Pinned => "pinned",
        Why::Bot => "bot",
        Why::MovedElsewhere => "moved to another place in the sidebar",
        Why::HasKeptChild => "a thread below it stays",
        Why::Changed => "changed since it was listed",
        Why::NotBelow => "not below this thread",
        Why::Unsaved => "unsaved work",
        Why::NotRecoverable => "unsaved work, and deleting is permanent here",
        Why::Unknown(other) => other,
    };
    Some(one_line(known))
}

fn describe(folder: &ThreadCleanupFolder) -> String {
    let path = one_line(&folder.path);
    if folder.unreadable {
        return format!("{path}: could not be read");
    }
    let parts: Vec<String> = [
        (folder.changed_files, "changed file"),
        (folder.ignored_files, "ignored file or folder"),
        (folder.unpushed_commits, "unpushed commit"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, what)| match (count, what) {
        (1, _) => format!("1 {what}"),
        (_, "ignored file or folder") => format!("{count} ignored files or folders"),
        _ => format!("{count} {what}s"),
    })
    .collect();
    format!("{path}: {}", parts.join(", "))
}

#[cfg(test)]
#[path = "thread_cleanup_cmd_tests.rs"]
mod tests;
