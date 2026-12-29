//! Reads made on this phone that their computers have not confirmed yet.
//!
//! A computer keeps the read mark of its own threads and never moves it back, so sending a read again is safe. A read
//! stays here until its computer took it or refused it for good, also while the app is closed. Nothing here has a timer:
//! reads go out at a tap, on a new connection, and when a linked machine is heard again.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Marks one `mark_read_many` may name (`MARK_READ_MANY_MAX` in goat2-contracts).
pub const READS_PER_COMMAND: usize = 500;
/// Reads that are kept at most. A read past it is refused, and none that waits is dropped for it.
pub const MAX_WAITING_READS: usize = 5_000;
/// Commands on the way to one machine at once when it takes only single marks.
const SINGLE_READS_AT_ONCE: usize = 4;
/// A machine that could not be reached is asked again when it is heard this long after.
const RETRY_AFTER_MS: u64 = 30_000;

/// The paired host that carries a command, and the linked machine that owns the threads when it is another one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ReadRoute {
    pub host_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
}

/// A thread that was read up to `seq`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadMark {
    /// The thread as the app names it.
    pub key: String,
    #[serde(flatten)]
    pub route: ReadRoute,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_name: Option<String>,
    /// The thread as its machine names it.
    pub thread_id: String,
    pub seq: u64,
}

/// One command to send. Hand the token back with the answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadCommand {
    pub token: u64,
    pub route: ReadRoute,
    pub machine_name: Option<String>,
    /// True for `mark_read_many`, false for a single `mark_read`.
    pub is_batch: bool,
    pub marks: Vec<ReadMark>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadAnswer {
    /// Marked, except for these threads (as their machine names them), which it does not have.
    Taken { missing: Vec<String> },
    /// The machine does not take a batch and marked nothing.
    BatchRefused,
    /// Sending it again would not help.
    Refused,
    /// The machine is away, or did not answer.
    NotReached,
}

/// Refusals of a batch by a host or machine that does not know it. It marked nothing. Phones get the code of a refusal
/// without its reason, so an older machine's `remote_outdated` arrives as `failed_precondition`.
const BATCH_REFUSALS: [&str; 5] = [
    "failed_precondition",
    "remote_outdated",
    "invalid_request",
    "bad_frame",
    "remote_unsupported",
];
/// Failures that say nothing about the threads. The read mark only moves forward, so sending it again is safe.
const PASSING_FAILURES: [&str; 8] = [
    "unavailable",
    "peer_unreachable",
    "internal",
    "unknown_outcome",
    "outcome_unknown",
    "resource_exhausted",
    "deadline_exceeded",
    "timeout",
];

impl ReadAnswer {
    /// Reads the answer of a host.
    pub fn from_value(is_batch: bool, value: &serde_json::Value) -> Self {
        if !is_batch {
            return Self::Taken {
                missing: Vec::new(),
            };
        }
        // An answer without the result of each thread says nothing about any of them.
        let Some(failed) = value["markReadMany"]["failed"].as_array() else {
            return Self::Refused;
        };
        let missing = failed
            .iter()
            .filter_map(|entry| entry["threadId"].as_str().map(str::to_owned))
            .collect();
        Self::Taken { missing }
    }

    /// Reads a failure. None when the command got no answer at all.
    pub fn from_error(is_batch: bool, code: Option<&str>) -> Self {
        match code {
            None => Self::NotReached,
            Some(code) if PASSING_FAILURES.contains(&code) => Self::NotReached,
            Some(code) if is_batch && BATCH_REFUSALS.contains(&code) => Self::BatchRefused,
            Some(_) => Self::Refused,
        }
    }
}

/// What became of the marks of one command. Others are still waiting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadOutcome {
    pub read: Vec<ReadMark>,
    pub refused: Vec<ReadMark>,
}

#[derive(Clone, Debug)]
struct Waiting {
    mark: ReadMark,
    /// The command that carries it, and the sequence it named.
    sent: Option<(u64, u64)>,
}

#[derive(Clone, Debug)]
struct Host {
    connection: String,
    takes_batches: bool,
    forwards_reads: bool,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    version: u32,
    reads: Vec<ReadMark>,
}

const SAVED_VERSION: u32 = 1;

#[derive(Clone, Debug, Default)]
pub struct ReadQueue {
    waiting: BTreeMap<String, Waiting>,
    hosts: BTreeMap<String, Host>,
    /// Machines that could not be reached, with the time of the failure.
    away: BTreeMap<ReadRoute, u64>,
    unbatched: BTreeSet<ReadRoute>,
    last_token: u64,
}

impl ReadQueue {
    /// The reads of [Self::save]. Anything else starts empty.
    pub fn restore(saved: &str) -> Self {
        let mut queue = Self::default();
        if let Ok(saved) = serde_json::from_str::<Saved>(saved)
            && saved.version == SAVED_VERSION
        {
            queue.note(saved.reads);
        }
        queue
    }

    pub fn save(&self) -> String {
        let reads = self.waiting.values().map(|w| w.mark.clone()).collect();
        let saved = Saved {
            version: SAVED_VERSION,
            reads,
        };
        serde_json::to_string(&saved).unwrap_or_default()
    }

    /// Keeps the reads of a tap. An older read never replaces a newer one. Gives back the threads that were not kept.
    pub fn note(&mut self, marks: Vec<ReadMark>) -> Vec<String> {
        let mut left = Vec::new();
        for mark in marks {
            if let Some(held) = self.waiting.get_mut(&mark.key) {
                let seq = held.mark.seq.max(mark.seq);
                if held.mark.route != mark.route {
                    held.sent = None;
                }
                held.mark = ReadMark { seq, ..mark };
            } else if mark.seq == 0 || self.waiting.len() >= MAX_WAITING_READS {
                left.push(mark.key);
            } else {
                let key = mark.key.clone();
                self.waiting.insert(key, Waiting { mark, sent: None });
            }
        }
        left
    }

    /// The person marked these unread, or they are gone.
    pub fn forget(&mut self, keys: &[String]) {
        for key in keys {
            self.waiting.remove(key);
        }
    }

    /// The host was unpaired.
    pub fn forget_host(&mut self, host_id: &str) {
        self.host_gone(host_id);
        self.waiting.retain(|_, w| w.mark.route.host_id != host_id);
        self.away.retain(|route, _| route.host_id != host_id);
        self.unbatched.retain(|route| route.host_id != host_id);
    }

    /// A host said hello on `connection` and what it takes. Another connection asks for everything again.
    pub fn host_ready(
        &mut self,
        host_id: &str,
        connection: &str,
        takes_batches: bool,
        forwards_reads: bool,
    ) {
        if self
            .hosts
            .get(host_id)
            .is_none_or(|host| host.connection != connection)
        {
            self.host_gone(host_id);
            self.away.retain(|route, _| route.host_id != host_id);
            self.unbatched.retain(|route| route.host_id != host_id);
        }
        let host = Host {
            connection: connection.to_owned(),
            takes_batches,
            forwards_reads,
        };
        self.hosts.insert(host_id.to_owned(), host);
    }

    /// The connection ended. An answer that did not come is asked for again on the next one.
    pub fn host_gone(&mut self, host_id: &str) {
        self.hosts.remove(host_id);
        for waiting in self.waiting.values_mut() {
            if waiting.mark.route.host_id == host_id {
                waiting.sent = None;
            }
        }
    }

    /// A linked machine came back. True when its reads can go out that could not before.
    pub fn machine_back(&mut self, route: &ReadRoute) -> bool {
        self.away.remove(route).is_some()
    }

    /// News of a machine arrived. It is tried again, and this is true, when the last failure is old enough.
    pub fn machine_heard(&mut self, route: &ReadRoute, now_ms: u64) -> bool {
        self.away
            .get(route)
            .is_some_and(|since| now_ms.saturating_sub(*since) >= RETRY_AFTER_MS)
            && self.machine_back(route)
    }

    /// The commands to send now.
    pub fn next_commands(&mut self) -> Vec<ReadCommand> {
        let mut on_the_way: BTreeMap<ReadRoute, BTreeSet<u64>> = BTreeMap::new();
        let mut ready: BTreeMap<ReadRoute, Vec<String>> = BTreeMap::new();
        for (key, waiting) in &self.waiting {
            let route = &waiting.mark.route;
            if let Some((token, _)) = waiting.sent {
                on_the_way.entry(route.clone()).or_default().insert(token);
            } else if self.can_send(route) {
                ready.entry(route.clone()).or_default().push(key.clone());
            }
        }
        let mut commands = Vec::new();
        for (route, keys) in ready {
            let busy = on_the_way.get(&route).map_or(0, BTreeSet::len);
            let batches = !self.unbatched.contains(&route)
                && self
                    .hosts
                    .get(&route.host_id)
                    .is_some_and(|host| host.takes_batches);
            if batches && busy == 0 && keys.len() > 1 {
                let some = &keys[..keys.len().min(READS_PER_COMMAND)];
                commands.extend(self.command(&route, some, true));
            } else if !batches || busy == 0 {
                let room = SINGLE_READS_AT_ONCE.saturating_sub(busy);
                for key in keys.chunks(1).take(room) {
                    commands.extend(self.command(&route, key, false));
                }
            }
        }
        commands
    }

    fn can_send(&self, route: &ReadRoute) -> bool {
        !self.away.contains_key(route)
            && self
                .hosts
                .get(&route.host_id)
                .is_some_and(|host| route.node_id.is_none() || host.forwards_reads)
    }

    fn command(
        &mut self,
        route: &ReadRoute,
        keys: &[String],
        is_batch: bool,
    ) -> Option<ReadCommand> {
        self.last_token += 1;
        let token = self.last_token;
        let mut marks = Vec::with_capacity(keys.len());
        for key in keys {
            let waiting = self.waiting.get_mut(key)?;
            waiting.sent = Some((token, waiting.mark.seq));
            marks.push(waiting.mark.clone());
        }
        Some(ReadCommand {
            token,
            route: route.clone(),
            machine_name: marks.first()?.machine_name.clone(),
            is_batch,
            marks,
        })
    }

    /// Takes the answer of a command. One that nobody waits for any more changes nothing.
    pub fn finish(&mut self, token: u64, answer: &ReadAnswer, now_ms: u64) -> ReadOutcome {
        let keys: Vec<String> = self
            .waiting
            .iter()
            .filter(|(_, w)| w.sent.is_some_and(|(sent, _)| sent == token))
            .map(|(key, _)| key.clone())
            .collect();
        let mut outcome = ReadOutcome::default();
        for key in keys {
            let Some(waiting) = self.waiting.get_mut(&key) else {
                continue;
            };
            let seq = waiting.sent.take().map_or(0, |(_, seq)| seq);
            let mark = ReadMark {
                seq,
                ..waiting.mark.clone()
            };
            match answer {
                ReadAnswer::BatchRefused => {
                    self.unbatched.insert(mark.route);
                    continue;
                }
                ReadAnswer::NotReached => {
                    self.away.insert(mark.route, now_ms);
                    continue;
                }
                ReadAnswer::Refused => outcome.refused.push(mark),
                ReadAnswer::Taken { missing } if missing.contains(&mark.thread_id) => {
                    outcome.refused.push(mark);
                }
                ReadAnswer::Taken { .. } => outcome.read.push(mark),
            }
            // A read made meanwhile goes further and still has to be sent.
            if self.waiting.get(&key).is_some_and(|w| w.mark.seq <= seq) {
                self.waiting.remove(&key);
            }
        }
        outcome
    }

    /// The machines that reads wait for.
    pub fn routes(&self) -> BTreeSet<&ReadRoute> {
        self.waiting.values().map(|w| &w.mark.route).collect()
    }

    /// Every waiting read, by the app's name of the thread.
    pub fn waiting(&self) -> impl Iterator<Item = (&str, u64)> {
        self.waiting
            .iter()
            .map(|(key, waiting)| (key.as_str(), waiting.mark.seq))
    }
}

/// Whether a thread shows as unread: its card says so, and no waiting read of this phone reaches the end of the card.
pub fn shows_unread(card_unread: bool, applied_seq: u64, read_here: Option<u64>) -> bool {
    card_unread && read_here.is_none_or(|seq| applied_seq > seq)
}
