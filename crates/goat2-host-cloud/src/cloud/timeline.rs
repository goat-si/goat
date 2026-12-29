//! The conversation of each session: `<data dir>/cloud/timelines/<id>.json`, readable by this user only.
//!
//! It holds what a person sent from here and what the provider told this machine, redacted like everything else a driver returns. Only
//! the answer about one session carries it, so the list stays small. Losing it loses no session: a file that cannot be read is no
//! conversation, and the session goes on.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use goat2_contracts::{CloudAgentTimelineEntry, CloudAgentTimelineKind as Kind};
use goat2_engine_api::private_fs::create_private_dir_all;
use goat2_host_kit::durable_fs::write_file_atomic_with_mode;
use serde::{Deserialize, Serialize};

/// Entries kept. The oldest go first.
const MAX_ENTRIES: usize = 300;
/// Characters kept of one entry's text.
const MAX_TEXT: usize = 16_000;
/// Bytes of text kept for a session, so one answer stays far below what a connection to another machine carries.
const MAX_BYTES: usize = 256 * 1024;

/// Something to add to a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Note {
    Prompt(String),
    Agent(String),
    Steps(u32),
    PullRequest(String),
    Failed(Option<String>),
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    entries: Vec<CloudAgentTimelineEntry>,
}

pub(super) struct Timelines {
    dir: PathBuf,
    /// Held while a file is read and written again.
    writing: Mutex<()>,
}

fn short(text: &str) -> String {
    text.chars().take(MAX_TEXT).collect()
}

fn size(entry: &CloudAgentTimelineEntry) -> usize {
    entry.text.as_ref().map_or(0, String::len) + 128
}

/// The newest entry that is a message, of the agent or of the person.
fn last_message(entries: &[CloudAgentTimelineEntry]) -> Option<&CloudAgentTimelineEntry> {
    (entries.iter().rev())
        .find(|entry| matches!(entry.kind, Kind::AgentMessage | Kind::UserMessage))
}

/// Whether the agent's last words are known already. An answer can come again as a whole, with every step before those words.
fn repeats(entries: &[CloudAgentTimelineEntry], notes: &[Note], works: bool) -> bool {
    let words = notes.iter().rev().find_map(|note| match note {
        Note::Agent(text) => Some(short(text)),
        _ => None,
    });
    let asks = notes.iter().any(|note| matches!(note, Note::Prompt(_)));
    !asks && words.is_some_and(|words| is_known(entries, &words, works))
}

/// works: the session still works, so a text that was there before may be the answer to an earlier message, read once more.
fn is_known(entries: &[CloudAgentTimelineEntry], text: &str, works: bool) -> bool {
    let agent = |entry: &&CloudAgentTimelineEntry| entry.kind == Kind::AgentMessage;
    let last = if works {
        entries.iter().rev().find(agent)
    } else {
        last_message(entries).filter(agent)
    };
    last.is_some_and(|entry| entry.text.as_deref() == Some(text))
}

fn add(entries: &mut Vec<CloudAgentTimelineEntry>, note: Note, at: &str, works: bool) {
    let id = entries.last().map_or(1, |entry| entry.id.saturating_add(1));
    let mut entry = CloudAgentTimelineEntry {
        id,
        kind: Kind::AgentMessage,
        at: at.to_owned(),
        text: None,
        url: None,
        count: None,
    };
    match note {
        Note::Prompt(text) => {
            entry.kind = Kind::UserMessage;
            entry.text = Some(short(&text));
        }
        Note::Agent(text) => {
            let text = short(&text);
            if text.trim().is_empty() || is_known(entries, &text, works) {
                return;
            }
            entry.text = Some(text);
        }
        Note::Steps(0) => return,
        Note::Steps(count) => {
            if let Some(last) = entries.last_mut()
                && last.kind == Kind::ToolSummary
            {
                last.count = Some(last.count.unwrap_or(0).saturating_add(count));
                return;
            }
            entry.kind = Kind::ToolSummary;
            entry.count = Some(count);
        }
        Note::PullRequest(url) => {
            entry.kind = Kind::PullRequest;
            entry.url = Some(url);
        }
        Note::Failed(text) => {
            entry.kind = Kind::Error;
            entry.text = text.as_deref().map(short);
        }
    }
    entries.push(entry);
}

fn trim(entries: &mut Vec<CloudAgentTimelineEntry>) {
    let mut bytes = 0;
    let kept = (entries.iter().rev())
        .take(MAX_ENTRIES)
        .take_while(|entry| {
            bytes += size(entry);
            bytes <= MAX_BYTES
        })
        .count();
    entries.drain(..entries.len() - kept);
}

impl Timelines {
    pub(super) fn new(cloud: &Path) -> Self {
        Self {
            dir: cloud.join("timelines"),
            writing: Mutex::default(),
        }
    }

    /// Only for the id of a row in the book, which this machine made.
    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    pub(super) fn read(&self, id: &str) -> io::Result<Vec<CloudAgentTimelineEntry>> {
        match std::fs::read(self.path(id)) {
            Ok(bytes) => Ok(serde_json::from_slice::<File>(&bytes)?.entries),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub(super) fn append(
        &self,
        id: &str,
        mut notes: Vec<Note>,
        at: &str,
        works: bool,
    ) -> io::Result<()> {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let before = self.read(id)?;
        let mut entries = before.clone();
        if repeats(&entries, &notes, works) {
            notes.retain(|note| !matches!(note, Note::Agent(_) | Note::Steps(_)));
        }
        for note in notes {
            add(&mut entries, note, at, works);
        }
        if entries == before {
            return Ok(());
        }
        trim(&mut entries);
        create_private_dir_all(&self.dir)?;
        let bytes = serde_json::to_vec(&File { entries })?;
        write_file_atomic_with_mode(&self.path(id), &bytes, 0o600)
    }

    pub(super) fn remove(&self, id: &str) {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = std::fs::remove_file(self.path(id))
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "the conversation of a cloud session could not be removed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: &str = "2026-12-24T00:00:00.000Z";

    fn agent(text: &str) -> Note {
        Note::Agent(text.into())
    }
    fn shown(entries: &[CloudAgentTimelineEntry]) -> Vec<String> {
        let detail = |entry: &CloudAgentTimelineEntry| {
            let count = entry.count.map(|count| count.to_string());
            (entry.text.clone()).or(entry.url.clone()).or(count)
        };
        (entries.iter())
            .map(|entry| {
                format!(
                    "{} {}",
                    entry.kind.as_str(),
                    detail(entry).unwrap_or_default()
                )
            })
            .collect()
    }

    #[test]
    fn an_answer_of_several_steps_that_comes_again_is_not_repeated() {
        let dir = tempfile::tempdir().unwrap();
        let timelines = Timelines::new(dir.path());
        let ask = vec![Note::Prompt("Fix it".into())];
        timelines.append("a", ask, AT, true).unwrap();
        for _ in 0..2 {
            let answer = vec![
                Note::Steps(2),
                agent("Found it."),
                Note::Steps(1),
                agent("Done."),
            ];
            timelines.append("a", answer, AT, false).unwrap();
        }
        let expected = [
            "user_message Fix it",
            "tool_summary 2",
            "agent_message Found it.",
            "tool_summary 1",
            "agent_message Done.",
        ];
        assert_eq!(shown(&timelines.read("a").unwrap()), expected);
    }

    #[test]
    fn a_conversation_is_kept_in_order_and_an_answer_read_again_is_not_repeated() {
        let dir = tempfile::tempdir().unwrap();
        let timelines = Timelines::new(dir.path());
        assert_eq!(timelines.read("a").unwrap(), []);
        let first = vec![Note::Prompt("Fix it".into()), Note::Steps(2)];
        timelines.append("a", first, AT, true).unwrap();
        timelines
            .append("a", vec![Note::Steps(1), agent("Done.")], AT, false)
            .unwrap();
        timelines
            .append("a", vec![agent("Done.")], AT, false)
            .unwrap();
        // The next turn works, and the provider still names the answer of the turn before.
        let next = vec![Note::Prompt("And the tests".into()), agent("Done.")];
        timelines.append("a", next, AT, true).unwrap();
        // It ends with the same words.
        timelines
            .append("a", vec![agent("Done.")], AT, false)
            .unwrap();
        let entries = timelines.read("a").unwrap();
        let expected = [
            "user_message Fix it",
            "tool_summary 3",
            "agent_message Done.",
            "user_message And the tests",
            "agent_message Done.",
        ];
        assert_eq!(shown(&entries), expected);
        let ids: Vec<u32> = entries.iter().map(|entry| entry.id).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode =
                |path: PathBuf| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(timelines.path("a")), 0o600);
            assert_eq!(mode(timelines.dir.clone()), 0o700);
        }
        timelines.remove("a");
        assert_eq!(timelines.read("a").unwrap(), []);
    }

    #[test]
    fn a_long_conversation_loses_its_oldest_entries_and_keeps_its_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let timelines = Timelines::new(dir.path());
        let many = (0..MAX_ENTRIES + 5)
            .map(|n| agent(&n.to_string()))
            .collect();
        timelines.append("a", many, AT, false).unwrap();
        let entries = timelines.read("a").unwrap();
        assert_eq!((entries.len(), entries[0].id), (MAX_ENTRIES, 6));
        let long = (0..40).map(|n| agent(&format!("{n}{}", "ü".repeat(MAX_TEXT))));
        timelines.append("a", long.collect(), AT, false).unwrap();
        let entries = timelines.read("a").unwrap();
        assert!(entries.iter().map(size).sum::<usize>() <= MAX_BYTES);
        let last = entries
            .last()
            .and_then(|entry| entry.text.as_deref())
            .unwrap();
        assert!(last.starts_with("39ü") && last.chars().count() == MAX_TEXT);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error_and_stays() {
        let dir = tempfile::tempdir().unwrap();
        let timelines = Timelines::new(dir.path());
        std::fs::create_dir_all(&timelines.dir).unwrap();
        std::fs::write(timelines.path("a"), "{ not json").unwrap();
        assert!(timelines.read("a").is_err());
        assert!(timelines.append("a", vec![agent("x")], AT, false).is_err());
        assert_eq!(
            std::fs::read_to_string(timelines.path("a")).unwrap(),
            "{ not json"
        );
    }
}
