//! Which threads a disconnect of one Google Workspace connector affects, and from which line on.
//! Pure: the host reads the logs into [ThreadFacts] and asks [affected].
//!
//! A thread is affected from the start of the first run that called the connector. What came back can
//! then have been repeated in every later line, and in every thread that took text from those lines:
//! children, launched threads, side chats, forks, threads that got a message from it, and the parent
//! that could read it. The rules prefer a range that is too wide over one that is too narrow
//! (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md).

use std::collections::BTreeMap;

use goat2_contracts::{
    EngineDriver, LogEvent, LogLine, ThreadId, TurnItemBody, connector_disconnect_tombstone,
    google_connector_sources, names_an_mcp_server,
};

use crate::google_ledger::GoogleAccess;

/// What the rules need to know about one thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadFacts {
    pub last_seq: u64,
    /// The source thread and its last line the fork holds.
    pub forked_from: Option<(ThreadId, u64)>,
    pub side_chat_of: Option<ThreadId>,
    /// The parent, and the thread whose agent launched this one.
    pub made_by: Vec<ThreadId>,
    pub runs: Vec<Run>,
    /// Text that came from another thread: the line it came in on and its time.
    pub received: Vec<(u64, String, ThreadId)>,
    /// Children this thread started or heard from, and the first line that names each.
    pub children: BTreeMap<ThreadId, u64>,
    /// Per connector, the first row that a tool of it produced.
    pub rows: BTreeMap<&'static str, u64>,
    pub created_at: String,
    /// When an engine that does not always name a call's MCP server first wrote a row without one.
    pub unnamed_row_at: Option<String>,
    /// Whether the engine of the current run is one of those.
    hides_names: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub start_seq: u64,
    pub started_at: String,
    pub finished_at: Option<String>,
}

impl ThreadFacts {
    /// Take in one line. Lines come oldest first.
    pub fn add(&mut self, line: &LogLine) {
        self.last_seq = line.seq;
        let at = &line.at;
        match &line.event {
            LogEvent::ThreadCreated(created) => {
                self.created_at.clone_from(at);
                self.forked_from = created
                    .forked_from
                    .as_ref()
                    .map(|fork| (fork.thread_id.clone(), fork.seq));
                self.side_chat_of.clone_from(&created.side_chat_of);
                self.made_by = created
                    .parent
                    .iter()
                    .map(|parent| parent.thread_id.clone())
                    .chain(
                        created
                            .launched_by
                            .iter()
                            .map(|by| ThreadId::from(by.thread_id.as_str())),
                    )
                    .collect();
            }
            LogEvent::RunStarted(started) => {
                if let Some(engine) = &started.engine_ref {
                    self.hides_names = !matches!(
                        engine.driver,
                        EngineDriver::Codex | EngineDriver::ClaudeAgent
                    );
                }
                self.runs.push(Run {
                    start_seq: line.seq,
                    started_at: at.clone(),
                    finished_at: None,
                });
            }
            LogEvent::RunFinished(_) => {
                if let Some(run) = self.runs.last_mut() {
                    run.finished_at = Some(at.clone());
                }
            }
            LogEvent::InputAccepted(input) => {
                let from = input
                    .sender_thread_id
                    .iter()
                    .chain(input.source.iter().map(|source| &source.thread_id))
                    .chain(input.quoted_message.iter().filter_map(|quote| {
                        // Thread ids of another machine say nothing about this one's threads.
                        let here = quote.source_machine_id.is_none();
                        quote.source_thread_id.as_ref().filter(|_| here)
                    }));
                self.received
                    .extend(from.map(|thread| (line.seq, at.clone(), thread.clone())));
            }
            LogEvent::ChildStarted(child) => {
                self.children
                    .entry(child.child_thread_id.clone())
                    .or_insert(line.seq);
            }
            LogEvent::ChildReported(child) => {
                self.children
                    .entry(child.child_thread_id.clone())
                    .or_insert(line.seq);
                self.received
                    .push((line.seq, at.clone(), child.child_thread_id.clone()));
            }
            // A row an earlier disconnect emptied holds nothing any more.
            LogEvent::ItemCompleted(done)
                if connector_disconnect_tombstone(&done.item).is_none() =>
            {
                for connector in google_connector_sources(&done.item) {
                    self.rows.entry(connector).or_insert(line.seq);
                }
                if self.hides_names && self.unnamed_row_at.is_none() && unnamed(&done.item.body) {
                    self.unnamed_row_at = Some(at.clone());
                }
            }
            _ => {}
        }
    }

    /// The start of the run that was active at `seq`, else the first line.
    fn run_start(&self, seq: u64) -> u64 {
        self.runs
            .iter()
            .rev()
            .find(|run| run.start_seq <= seq)
            .map_or(1, |run| run.start_seq)
    }

    /// The first run active at `at` or started after it.
    fn first_run_since(&self, at: &str) -> Option<u64> {
        self.runs
            .iter()
            .find(|run| {
                run.finished_at
                    .as_deref()
                    .is_none_or(|end| !before(end, at))
            })
            .map(|run| run.start_seq)
    }

    /// When line `seq` was written, no later than that.
    fn time_of(&self, seq: u64) -> &str {
        self.runs
            .iter()
            .rev()
            .find(|run| run.start_seq <= seq)
            .map_or(self.created_at.as_str(), |run| run.started_at.as_str())
    }
}

/// Whether a row can be a connector's call whose name the engine lost.
fn unnamed(body: &TurnItemBody) -> bool {
    match body {
        TurnItemBody::DynamicTool { tool_name, .. } => {
            !tool_name.as_deref().is_some_and(names_an_mcp_server)
        }
        TurnItemBody::CommandExecution { .. }
        | TurnItemBody::FileChange { .. }
        | TurnItemBody::FileSearch { .. }
        | TurnItemBody::WebSearch { .. } => true,
        _ => false,
    }
}

/// Threads outside `found` that may have called a connector all the same: rows without a server's name
/// from before the gateway kept its own record, which `began` says.
pub fn uncertain(
    threads: &BTreeMap<ThreadId, ThreadFacts>,
    found: &BTreeMap<ThreadId, Affected>,
    began: &str,
) -> Vec<ThreadId> {
    threads
        .iter()
        .filter(|(id, facts)| {
            !found.contains_key(*id)
                && facts
                    .unnamed_row_at
                    .as_deref()
                    .is_some_and(|at| before(at, began))
        })
        .map(|(id, _)| id.clone())
        .collect()
}

/// Whether time `a` is before `b`. Times that cannot be read count as not before, which keeps a run in.
fn before(a: &str, b: &str) -> bool {
    let read = |at: &str| chrono::DateTime::parse_from_rfc3339(at).ok();
    matches!((read(a), read(b)), (Some(a), Some(b)) if a < b)
}

/// Why a thread is in the set, for the counts a person sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Affected {
    /// The first affected line.
    pub start_seq: u64,
    /// No later than when that line was written.
    pub since: String,
    /// A child, a launched thread, a side chat or a fork.
    pub derived: bool,
}

/// Every affected thread of `threads`, from the gateway's entries, the tool rows and the links between
/// threads. A thread the gateway knows and `threads` does not is gone, but what it gave to others is
/// still followed.
pub fn affected(
    connector: &str,
    threads: &BTreeMap<ThreadId, ThreadFacts>,
    ledger: &[GoogleAccess],
) -> BTreeMap<ThreadId, Affected> {
    let mut known = threads.clone();
    for entry in ledger {
        known
            .entry(entry.thread_id.clone())
            .or_insert_with(|| ThreadFacts {
                created_at: entry.at.clone(),
                ..ThreadFacts::default()
            });
    }
    let live = threads;
    let threads = &known;
    let mut starts: BTreeMap<ThreadId, u64> = BTreeMap::new();
    for (id, facts) in threads {
        if let Some(seq) = facts.rows.get(connector) {
            starts.insert(id.clone(), facts.run_start(*seq));
        }
    }
    for entry in ledger {
        if let Some(facts) = threads.get(&entry.thread_id) {
            let start = entry.after_seq.map_or(1, |seq| facts.run_start(seq));
            widen(&mut starts, &entry.thread_id, start);
        }
    }
    // Every step only lowers a start or adds a thread, so this ends.
    loop {
        let mut changed = false;
        for (id, facts) in threads {
            if let Some(start) = earliest_link(id, facts, threads, &starts) {
                changed |= widen(&mut starts, id, start);
            }
        }
        if !changed {
            break;
        }
    }
    starts
        .into_iter()
        .filter(|(id, _)| live.contains_key(id))
        .map(|(id, start_seq)| {
            let facts = &threads[&id];
            let derived = facts.forked_from.is_some()
                || facts.side_chat_of.is_some()
                || !facts.made_by.is_empty();
            let since = facts.time_of(start_seq).to_owned();
            (
                id,
                Affected {
                    start_seq,
                    since,
                    derived,
                },
            )
        })
        .collect()
}

fn widen(starts: &mut BTreeMap<ThreadId, u64>, id: &ThreadId, start: u64) -> bool {
    let held = starts.entry(id.clone()).or_insert(u64::MAX);
    let lower = start < *held;
    *held = start.min(*held);
    lower
}

/// The earliest line on which `facts` took something from the affected part of another thread.
fn earliest_link(
    id: &ThreadId,
    facts: &ThreadFacts,
    threads: &BTreeMap<ThreadId, ThreadFacts>,
    starts: &BTreeMap<ThreadId, u64>,
) -> Option<u64> {
    let source = |thread: &ThreadId| Some((threads.get(thread)?, *starts.get(thread)?));
    let mut found: Vec<u64> = Vec::new();
    if let Some((from, seq)) = &facts.forked_from
        && let Some((_, start)) = source(from)
        && *seq >= start
    {
        found.push(1);
    }
    // A side chat reads the main thread again before each of its turns.
    if let Some((main, start)) = facts.side_chat_of.as_ref().and_then(source) {
        found.extend(facts.first_run_since(main.time_of(start)));
    }
    for maker in &facts.made_by {
        let Some((made_by, start)) = source(maker) else {
            continue;
        };
        // The line that names the child is exact. A launch leaves none, so its time decides.
        let made_after = made_by.children.get(id).map_or_else(
            || !before(&facts.created_at, made_by.time_of(start)),
            |seq| *seq >= start,
        );
        if made_after {
            found.push(1);
        }
    }
    for (seq, at, from) in &facts.received {
        if let Some((sender, start)) = source(from)
            && !before(at, sender.time_of(start))
        {
            found.push(*seq);
        }
    }
    // A parent, or the thread that launched another, can read it at any time.
    for (child, child_facts) in threads {
        if (child_facts.made_by.contains(id) || facts.children.contains_key(child))
            && let Some((child, start)) = source(child)
        {
            found.extend(facts.first_run_since(child.time_of(start)));
        }
    }
    found.into_iter().min()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str) -> ThreadId {
        ThreadId::new(name)
    }

    fn at(minute: u32) -> String {
        format!("2026-12-23T10:{minute:02}:00Z")
    }

    /// A thread with a run every ten lines, one minute long, the first at `minute`.
    fn thread(minute: u32, runs: u32) -> ThreadFacts {
        ThreadFacts {
            last_seq: u64::from(runs) * 10 + 9,
            created_at: at(minute),
            runs: (0..runs)
                .map(|n| Run {
                    start_seq: u64::from(n + 1) * 10,
                    started_at: at(minute + n * 2),
                    finished_at: Some(at(minute + n * 2 + 1)),
                })
                .collect(),
            ..ThreadFacts::default()
        }
    }

    fn access(name: &str, after_seq: Option<u64>, minute: u32) -> GoogleAccess {
        GoogleAccess {
            connector_id: "gmail".into(),
            thread_id: id(name),
            after_seq,
            session_generation: None,
            at: at(minute),
        }
    }

    fn starts(
        threads: impl IntoIterator<Item = (&'static str, ThreadFacts)>,
        ledger: &[GoogleAccess],
    ) -> Vec<(String, u64)> {
        let threads = threads.into_iter().map(|(n, f)| (id(n), f)).collect();
        affected("gmail", &threads, ledger)
            .into_iter()
            .map(|(id, a)| (id.as_str().to_owned(), a.start_seq))
            .collect()
    }

    fn one(name: &str, seq: u64) -> Vec<(String, u64)> {
        vec![(name.to_owned(), seq)]
    }

    #[test]
    fn the_range_starts_at_the_run_that_called_and_other_threads_stay_out() {
        let mut named = thread(0, 3);
        named.rows.insert("gmail", 24);
        named.rows.insert("google-drive", 11);
        assert_eq!(
            starts([("a", named), ("b", thread(0, 3))], &[]),
            one("a", 20)
        );
        // The entry is written while run 2 is active. Without a line number everything counts.
        let entry = [access("a", Some(24), 2)];
        assert_eq!(starts([("a", thread(0, 3))], &entry), one("a", 20));
        let entry = [access("a", None, 2)];
        assert_eq!(starts([("a", thread(0, 3))], &entry), one("a", 1));
    }

    #[test]
    fn a_fork_counts_only_when_it_holds_affected_lines() {
        let fork = |seq| ThreadFacts {
            forked_from: Some((id("a"), seq)),
            ..thread(8, 1)
        };
        let entry = [access("a", Some(24), 2)];
        assert_eq!(
            starts(
                [("a", thread(0, 3)), ("early", fork(19)), ("late", fork(29))],
                &entry
            ),
            [("a".to_owned(), 20), ("late".to_owned(), 1)]
        );
    }

    #[test]
    fn children_and_launches_count_from_the_line_or_time_they_were_made() {
        let mut parent = thread(0, 3);
        parent.children = BTreeMap::from([(id("before"), 12), (id("after"), 25)]);
        let made = |minute| ThreadFacts {
            made_by: vec![id("a")],
            // Never active while or after the parent was affected.
            ..thread(minute, 0)
        };
        let entry = [access("a", Some(24), 2)];
        let found = starts(
            [
                ("a", parent),
                ("before", made(1)),
                ("after", made(3)),
                ("launched-before", made(1)),
                ("launched-after", made(4)),
            ],
            &entry,
        );
        assert_eq!(
            found,
            [
                ("a".to_owned(), 20),
                ("after".to_owned(), 1),
                ("launched-after".to_owned(), 1)
            ]
        );
    }

    #[test]
    fn a_parent_counts_from_its_first_run_that_could_read_the_child() {
        let child = ThreadFacts {
            made_by: vec![id("p")],
            ..thread(3, 1)
        };
        // The parent's runs are 0-1, 2-3 and 4-5. The child called at minute 3.
        let entry = [access("c", Some(11), 3)];
        assert_eq!(
            starts([("p", thread(0, 3)), ("c", child)], &entry),
            // The run that could read the child also made it, so the child counts as a whole.
            [("c".to_owned(), 1), ("p".to_owned(), 20)]
        );
    }

    #[test]
    fn a_message_from_an_affected_thread_carries_the_data_on_and_an_earlier_one_does_not() {
        let mut b = thread(0, 3);
        b.received = vec![(8, at(0), id("a")), (28, at(3), id("a"))];
        let entry = [access("a", Some(24), 2)];
        assert_eq!(
            starts([("a", thread(0, 3)), ("b", b.clone())], &entry),
            [("a".to_owned(), 20), ("b".to_owned(), 28)]
        );
        // The sender was deleted. Its entry still leads to what it sent.
        assert_eq!(starts([("b", b)], &entry), one("b", 28));
    }

    #[test]
    fn links_are_followed_through_several_threads_and_loops() {
        let side = ThreadFacts {
            side_chat_of: Some(id("a")),
            ..thread(4, 2)
        };
        let fork = ThreadFacts {
            forked_from: Some((id("side"), 12)),
            received: vec![(5, at(9), id("b"))],
            ..thread(9, 1)
        };
        let mut b = thread(9, 1);
        b.received = vec![(5, at(10), id("fork"))];
        let entry = [access("a", Some(24), 2)];
        assert_eq!(
            starts(
                [
                    ("a", thread(0, 3)),
                    ("b", b),
                    ("fork", fork),
                    ("side", side)
                ],
                &entry
            ),
            [
                ("a".to_owned(), 20),
                ("b".to_owned(), 5),
                ("fork".to_owned(), 1),
                ("side".to_owned(), 10)
            ]
        );
    }

    #[test]
    fn a_time_that_cannot_be_read_keeps_the_thread_in() {
        let mut b = thread(0, 1);
        b.received = vec![(8, "not a time".to_owned(), id("a"))];
        let entry = [access("a", Some(24), 2)];
        assert_eq!(starts([("a", thread(0, 3)), ("b", b)], &entry).len(), 2);
    }
}
