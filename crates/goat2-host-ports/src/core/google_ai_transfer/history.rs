//! Looks through the stored history of a chat for Google Workspace data: once for a chat older than
//! the recorded set, and again when a person asks whether a mark is right.
//!
//! A chat holds data it fetched itself and data that came with something from another chat. What came
//! from another chat can only carry what that chat held at the time, so each source is followed up to
//! the moment its content arrived.

use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::rc::Rc;

use chrono::{DateTime, Utc};
use goat2_contracts::{
    Actor, GoogleWorkspaceMarkBasis as Basis, InputSource, LogEvent, LogLine, ThreadCard, ThreadId,
};
use goat2_host_connectors::ConnectorService;
use goat2_host_connectors::google_ai_transfer::{
    KnownServers, connectors_in_line, threads_read_by_item,
};
use goat2_host_store::ThreadStore;

use super::{TaintUnavailable, WorkspaceSet};

type Time = DateTime<Utc>;
/// The whole history.
const EVER: Time = DateTime::<Utc>::MAX_UTC;

/// Data the chat fetched, or that was noted as it came in.
struct Proof {
    /// The earliest moment the chat can have had it. None: not known, so it always counts.
    since: Option<Time>,
    connectors: WorkspaceSet,
}

/// Something that came from another chat.
struct Source {
    thread: ThreadId,
    /// When it arrived.
    until: Time,
    /// The chat was made from it or got a message or result of it. False for one it only read.
    is_link: bool,
}

/// What the log of one chat says.
#[derive(Default)]
struct History {
    proofs: Vec<Proof>,
    sources: Vec<Source>,
    /// What an earlier look found, or what the chat was created with. That look did not mind when
    /// things arrived, so it is an answer to check and proves nothing.
    claims: WorkspaceSet,
    /// The log is there from its first line.
    whole: bool,
}

fn time_of(text: &str) -> Option<Time> {
    Some(DateTime::parse_from_rfc3339(text).ok()?.to_utc())
}

/// The time of each line. None when a time is unreadable or the clock moved back, since nothing can be
/// said about before and after then.
fn times_of(lines: &[LogLine]) -> Option<Vec<Time>> {
    let times: Vec<Time> = (lines.iter())
        .map(|line| time_of(&line.at))
        .collect::<Option<_>>()?;
    times.is_sorted().then_some(times)
}

impl History {
    fn read(
        lines: &[LogLine],
        card: &ThreadCard,
        known: &KnownServers,
        calls: &[(&'static str, Option<u64>)],
    ) -> Self {
        let times = times_of(lines);
        let at = |index: usize| times.as_ref().map(|times| times[index]);
        let mut found = Self {
            whole: (lines.first()).is_some_and(|l| matches!(l.event, LogEvent::ThreadCreated(_))),
            ..Self::default()
        };
        let created = found.whole.then(|| at(0)).flatten().unwrap_or(EVER);
        let parent = card.parent.as_ref().map(|parent| &parent.thread_id);
        let mut runs = BTreeMap::new();
        for (index, line) in lines.iter().enumerate() {
            let now = at(index);
            let until = now.unwrap_or(EVER);
            let mut from = |thread: &ThreadId| {
                let thread = thread.clone();
                found.sources.push(Source {
                    thread,
                    until,
                    is_link: true,
                });
            };
            match &line.event {
                LogEvent::RunStarted(run) => {
                    runs.entry(run.run_id.clone()).or_insert(now);
                }
                LogEvent::ChildReported(report) => from(&report.child_thread_id),
                LogEvent::InputAccepted(input) => {
                    let child = match &input.from {
                        InputSource::Child { thread_id } => Some(thread_id),
                        _ => None,
                    };
                    let merged = input.source.as_ref().map(|source| &source.thread_id);
                    let mut named = false;
                    for thread in input.sender_thread_id.iter().chain(child).chain(merged) {
                        named = true;
                        from(thread);
                    }
                    // An agent's message that does not say whose: the parent is the likely one.
                    if !named
                        && input.created_by == Some(Actor::Agent)
                        && let Some(parent) = parent
                    {
                        from(parent);
                    }
                }
                LogEvent::ItemCompleted(item) => {
                    let read = threads_read_by_item(&item.item);
                    let mut threads = read.threads;
                    if read.any_known {
                        let known = found.sources.iter().map(|s| s.thread.as_str().to_owned());
                        threads.extend(known);
                    }
                    found.sources.extend(threads.iter().map(|thread| Source {
                        thread: ThreadId::from(thread.as_str()),
                        until,
                        is_link: false,
                    }));
                }
                LogEvent::Checkpoint(checkpoint) if index == 0 => {
                    let held = checkpoint.fold.google_workspace_connectors.iter().flatten();
                    found.claims.extend(held.cloned());
                }
                LogEvent::GoogleWorkspaceData(data) => {
                    found.claims.retain(|claim| !data.cleared.contains(claim));
                    for thread in &data.from_thread_ids {
                        from(thread);
                    }
                }
                _ => {}
            }
            let connectors = connectors_in_line(line, known);
            if connectors.is_empty() {
                continue;
            }
            let since = match &line.event {
                LogEvent::ThreadCreated(_) => {
                    found.claims.extend(connectors);
                    continue;
                }
                // What came from another chat is as true as that chat's own mark was then.
                LogEvent::GoogleWorkspaceData(data)
                    if data.history_checked || !data.from_thread_ids.is_empty() =>
                {
                    found.claims.extend(connectors);
                    continue;
                }
                // The answer of a call cannot be there before its run or the call itself began.
                LogEvent::ItemCompleted(item) => now.and_then(|now| {
                    let run = runs.get(&item.run_id).copied().flatten();
                    let call = item.item.started_at.as_deref().and_then(time_of);
                    Some(run.max(call)?.min(now))
                }),
                _ => now,
            };
            found.proofs.push(Proof { since, connectors });
        }
        // Calls the gateway let through before there were marks, whatever is left of their rows. What
        // they returned came after that line of the log.
        for (connector, after) in calls {
            let index = after.and_then(|seq| lines.iter().position(|line| line.seq == seq));
            found.proofs.push(Proof {
                since: index.and_then(at),
                connectors: [(*connector).to_owned()].into(),
            });
        }
        let launcher = card.launched_by.as_ref();
        let launcher = launcher.map(|launcher| ThreadId::from(launcher.thread_id.as_str()));
        let forked = card.forked_from.as_ref().map(|from| &from.thread_id);
        for thread in parent.into_iter().chain(forked).chain(&launcher) {
            found.sources.push(Source {
                thread: thread.clone(),
                until: created,
                is_link: launcher.as_ref() != Some(thread),
            });
        }
        // A side chat sends its parent's text again with every turn.
        if let Some(thread) = card.side_chat_of.clone() {
            found.sources.push(Source {
                thread,
                until: EVER,
                is_link: true,
            });
        }
        found
    }
}

/// What a walk along the sources finds.
#[derive(Default)]
struct Found {
    /// Each connector, with the chat that has the proof.
    data: BTreeMap<String, ThreadId>,
    claims: Vec<(ThreadId, WorkspaceSet)>,
    /// Every log on the way was there from its first line.
    whole: bool,
}

struct Look<'a> {
    store: &'a dyn ThreadStore,
    known: &'a KnownServers,
    connectors: Option<&'a ConnectorService>,
    read: BTreeMap<String, Option<Rc<History>>>,
}

impl Look<'_> {
    fn recorded(&self, id: &ThreadId) -> Option<Vec<String>> {
        self.store.fold(id)?.google_workspace_connectors
    }

    /// None for a chat that is gone or lives on another machine: there is no log here to read.
    fn history(&mut self, id: &ThreadId) -> Result<Option<Rc<History>>, TaintUnavailable> {
        if let Some(read) = self.read.get(id.as_str()) {
            return Ok(read.clone());
        }
        let read = match self.store.card(id).filter(|card| card.machine.is_none()) {
            None => None,
            Some(card) => {
                let lines = self.store.read_after(id, 0).map_err(|_| TaintUnavailable)?;
                let calls = (self.connectors).map(|svc| svc.google_access.calls_of(id));
                let calls = calls.unwrap_or_default();
                let history = History::read(&lines, &card, self.known, &calls);
                Some(Rc::new(history))
            }
        };
        self.read.insert(id.as_str().to_owned(), read.clone());
        Ok(read)
    }

    /// Follows the sources of a chat. With `in_order` each one only up to when its content arrived.
    fn walk(&mut self, root: &ThreadId, in_order: bool) -> Result<Found, TaintUnavailable> {
        let mut found = Found {
            whole: true,
            ..Found::default()
        };
        let mut seen = BTreeSet::new();
        // The latest arrival first, so the first visit of a chat is the one that sees the most of it.
        let mut waiting = BinaryHeap::from([(EVER, root.as_str().to_owned())]);
        while let Some((until, key)) = waiting.pop() {
            if !seen.insert(key.clone()) {
                continue;
            }
            let id = ThreadId::from(key.as_str());
            // Known to hold none, now and so at any time before.
            if id != *root && self.recorded(&id).is_some_and(|held| held.is_empty()) {
                continue;
            }
            let Some(history) = self.history(&id)? else {
                found.whole = false;
                continue;
            };
            found.whole &= history.whole;
            for proof in &history.proofs {
                if !in_order || proof.since.is_none_or(|since| since <= until) {
                    for connector in &proof.connectors {
                        let first = || id.clone();
                        found.data.entry(connector.clone()).or_insert_with(first);
                    }
                }
            }
            if !history.claims.is_empty() {
                found.claims.push((id.clone(), history.claims.clone()));
            }
            for source in &history.sources {
                if !in_order {
                    waiting.push((EVER, source.thread.as_str().to_owned()));
                } else if source.until <= until || source.until == EVER {
                    let until = source.until.min(until);
                    waiting.push((until, source.thread.as_str().to_owned()));
                }
            }
        }
        Ok(found)
    }

    /// Whether what an earlier look said about a chat came only from things that happened later: with
    /// every log complete, there is a use of the connector, and none in time.
    fn is_explained(&mut self, id: &ThreadId, connector: &str) -> Result<bool, TaintUnavailable> {
        let ever = self.walk(id, false)?;
        Ok(ever.whole && ever.data.contains_key(connector))
    }

    /// Every connector on the way, whatever the order. The most a first look may find: a chat this one
    /// only read is a reason to keep a mark, never to make one. A read is guessed from any chat id in a
    /// call, and the look before this one did not follow reads either.
    fn at_most(&mut self, root: &ThreadId) -> Result<WorkspaceSet, TaintUnavailable> {
        let mut found = WorkspaceSet::new();
        let mut seen = BTreeSet::new();
        let mut waiting = vec![root.clone()];
        while let Some(id) = waiting.pop() {
            if !seen.insert(id.as_str().to_owned()) {
                continue;
            }
            if let Some(recorded) = self.recorded(&id) {
                found.extend(recorded);
                continue;
            }
            if let Some(history) = self.history(&id)? {
                let proofs = history.proofs.iter().flat_map(|proof| &proof.connectors);
                found.extend(proofs.chain(&history.claims).cloned());
                let links = history.sources.iter().filter(|source| source.is_link);
                waiting.extend(links.map(|source| source.thread.clone()));
            }
        }
        Ok(found)
    }
}

/// Looks through a chat older than the recorded set, with the chats its content came from.
pub fn scan_workspace_data(
    store: &dyn ThreadStore,
    known: &KnownServers,
    connectors: Option<&ConnectorService>,
    id: &ThreadId,
) -> Result<WorkspaceSet, TaintUnavailable> {
    let mut look = Look {
        store,
        known,
        connectors,
        read: BTreeMap::new(),
    };
    let walked = look.walk(id, true)?;
    let mut found: WorkspaceSet = walked.data.into_keys().collect();
    for (thread, claims) in walked.claims {
        for claim in claims {
            if !found.contains(&claim) && !look.is_explained(&thread, &claim)? {
                found.insert(claim);
            }
        }
    }
    let at_most = look.at_most(id)?;
    found.retain(|connector| at_most.contains(connector));
    Ok(found)
}

/// Where the data behind one connector of a mark is found now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkFinding {
    pub connector: String,
    pub basis: Basis,
    /// The chat with the proof, when it is another one.
    pub source: Option<ThreadId>,
}

/// Looks through a marked chat again, for each connector of its mark.
pub fn review_workspace_data(
    store: &dyn ThreadStore,
    known: &KnownServers,
    connectors: Option<&ConnectorService>,
    id: &ThreadId,
    marked: &WorkspaceSet,
) -> Result<Vec<MarkFinding>, TaintUnavailable> {
    let mut look = Look {
        store,
        known,
        connectors,
        read: BTreeMap::new(),
    };
    let walked = look.walk(id, true)?;
    let mut findings = Vec::new();
    for connector in marked {
        let (basis, source) = match walked.data.get(connector) {
            Some(thread) if thread == id => (Basis::UsedHere, None),
            Some(thread) => (Basis::Received, Some(thread.clone())),
            None => {
                let mut explained = look.is_explained(id, connector)?;
                for (thread, claims) in &walked.claims {
                    if explained && claims.contains(connector) {
                        explained = look.is_explained(thread, connector)?;
                    }
                }
                let basis = if explained {
                    Basis::NotFound
                } else {
                    Basis::Unproven
                };
                (basis, None)
            }
        };
        findings.push(MarkFinding {
            connector: connector.clone(),
            basis,
            source,
        });
    }
    Ok(findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_count_only_when_the_clock_never_moved_back() {
        let line = |at: &str| {
            let event = LogEvent::GoogleWorkspaceData(Default::default());
            LogLine::new(1, at, event)
        };
        let [five, four] = ["2026-12-23T00:00:05Z", "2026-12-23T00:00:04Z"].map(line);
        assert!(times_of(&[four.clone(), five.clone()]).is_some());
        assert!(times_of(&[five, four.clone()]).is_none());
        assert!(times_of(&[four, line("yesterday")]).is_none());
    }
}
