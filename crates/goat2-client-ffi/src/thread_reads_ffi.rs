//! Reads that wait for their computers, and the rows of Priority, for the native apps
//! (`goat2_client_core::domains::thread_reads`, `goat2_client_wire::priority_rows`).

use std::sync::{Mutex, MutexGuard, PoisonError};

use goat2_client_core::domains::thread_reads as core;
use goat2_client_wire::priority::{LaunchLift, ThreadPriorityRank};
use goat2_client_wire::priority_rows as priority;

#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct FfiReadRoute {
    /// The paired host.
    pub host_id: String,
    /// The linked machine that owns the threads. None for the host itself.
    pub node_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct FfiReadMark {
    /// The thread as the app names it.
    pub key: String,
    pub route: FfiReadRoute,
    pub machine_name: Option<String>,
    /// The thread as its machine names it.
    pub thread_id: String,
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiReadCommand {
    pub token: u64,
    pub host_id: String,
    /// `mark_read` or `mark_read_many`.
    pub method: String,
    pub is_batch: bool,
    pub params_json: String,
    pub marks: Vec<FfiReadMark>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiReadOutcome {
    pub read: Vec<FfiReadMark>,
    pub refused: Vec<FfiReadMark>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWaitingRead {
    pub key: String,
    pub seq: u64,
}

impl From<FfiReadRoute> for core::ReadRoute {
    fn from(route: FfiReadRoute) -> Self {
        Self {
            host_id: route.host_id,
            node_id: route.node_id,
        }
    }
}

impl From<FfiReadMark> for core::ReadMark {
    fn from(mark: FfiReadMark) -> Self {
        Self {
            key: mark.key,
            route: mark.route.into(),
            machine_name: mark.machine_name,
            thread_id: mark.thread_id,
            seq: mark.seq,
        }
    }
}

impl From<core::ReadMark> for FfiReadMark {
    fn from(mark: core::ReadMark) -> Self {
        Self {
            key: mark.key,
            route: FfiReadRoute {
                host_id: mark.route.host_id,
                node_id: mark.route.node_id,
            },
            machine_name: mark.machine_name,
            thread_id: mark.thread_id,
            seq: mark.seq,
        }
    }
}

fn command(command: core::ReadCommand) -> FfiReadCommand {
    let entry =
        |mark: &core::ReadMark| serde_json::json!({"threadId": mark.thread_id, "seq": mark.seq});
    let mut params = match command.marks.first() {
        Some(mark) if !command.is_batch => entry(mark),
        _ => {
            serde_json::json!({"entries": command.marks.iter().map(entry).collect::<Vec<_>>()})
        }
    };
    if let Some(node_id) = &command.route.node_id {
        let name = command.machine_name.as_ref().unwrap_or(node_id);
        params["machine"] = serde_json::json!({"nodeId": node_id, "name": name});
    }
    let method = if command.is_batch {
        "mark_read_many"
    } else {
        "mark_read"
    };
    FfiReadCommand {
        token: command.token,
        host_id: command.route.host_id,
        method: method.to_owned(),
        is_batch: command.is_batch,
        params_json: params.to_string(),
        marks: command.marks.into_iter().map(Into::into).collect(),
    }
}

/// The reads of this phone that wait for their computers. The app stores [Self::save] after a change and sends
/// [Self::next_commands].
#[derive(Debug, uniffi::Object)]
pub struct ReadQueueHandle {
    inner: Mutex<core::ReadQueue>,
}

impl ReadQueueHandle {
    fn lock(&self) -> MutexGuard<'_, core::ReadQueue> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[uniffi::export]
impl ReadQueueHandle {
    #[uniffi::constructor]
    pub fn new(saved: Option<String>) -> Self {
        let queue = saved.map_or_else(core::ReadQueue::default, |saved| {
            core::ReadQueue::restore(&saved)
        });
        Self {
            inner: Mutex::new(queue),
        }
    }

    pub fn save(&self) -> String {
        self.lock().save()
    }

    /// Gives back the threads that could not be kept.
    pub fn note(&self, marks: Vec<FfiReadMark>) -> Vec<String> {
        self.lock()
            .note(marks.into_iter().map(Into::into).collect())
    }

    pub fn forget(&self, keys: Vec<String>) {
        self.lock().forget(&keys);
    }

    pub fn forget_host(&self, host_id: String) {
        self.lock().forget_host(&host_id);
    }

    pub fn host_ready(
        &self,
        host_id: String,
        connection: String,
        takes_batches: bool,
        forwards_reads: bool,
    ) {
        self.lock()
            .host_ready(&host_id, &connection, takes_batches, forwards_reads);
    }

    pub fn host_gone(&self, host_id: String) {
        self.lock().host_gone(&host_id);
    }

    /// True when reads can go out that could not before.
    pub fn machine_back(&self, route: FfiReadRoute) -> bool {
        self.lock().machine_back(&route.into())
    }

    /// True when reads can go out that could not before.
    pub fn machine_heard(&self, route: FfiReadRoute, now_ms: u64) -> bool {
        self.lock().machine_heard(&route.into(), now_ms)
    }

    pub fn next_commands(&self) -> Vec<FfiReadCommand> {
        self.lock()
            .next_commands()
            .into_iter()
            .map(command)
            .collect()
    }

    /// Takes the answer of a command as its host gave it, or the code of its failure. Neither when no answer came.
    pub fn finish(
        &self,
        token: u64,
        is_batch: bool,
        answer_json: Option<String>,
        error_code: Option<String>,
        now_ms: u64,
    ) -> FfiReadOutcome {
        let answer = match answer_json {
            Some(json) => core::ReadAnswer::from_value(
                is_batch,
                &serde_json::from_str(&json).unwrap_or_default(),
            ),
            None => core::ReadAnswer::from_error(is_batch, error_code.as_deref()),
        };
        let outcome = self.lock().finish(token, &answer, now_ms);
        FfiReadOutcome {
            read: outcome.read.into_iter().map(Into::into).collect(),
            refused: outcome.refused.into_iter().map(Into::into).collect(),
        }
    }

    /// The machines that reads wait for.
    pub fn routes(&self) -> Vec<FfiReadRoute> {
        self.lock()
            .routes()
            .into_iter()
            .map(|route| FfiReadRoute {
                host_id: route.host_id.clone(),
                node_id: route.node_id.clone(),
            })
            .collect()
    }

    pub fn waiting(&self) -> Vec<FfiWaitingRead> {
        self.lock()
            .waiting()
            .map(|(key, seq)| FfiWaitingRead {
                key: key.to_owned(),
                seq,
            })
            .collect()
    }
}

/// Whether a thread shows as unread while a read of this phone waits.
#[uniffi::export]
pub fn thread_shows_unread(card_unread: bool, applied_seq: u64, read_here: Option<u64>) -> bool {
    core::shows_unread(card_unread, applied_seq, read_here)
}

/// What decides whether a thread shows as unread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct FfiThreadNews {
    pub card_unread: bool,
    pub applied_seq: u64,
    pub read_here: Option<u64>,
}

/// [thread_shows_unread] for a list, in its order. Android pays for each call, so it asks once for a list.
#[uniffi::export]
pub fn threads_show_unread(threads: Vec<FfiThreadNews>) -> Vec<bool> {
    threads
        .into_iter()
        .map(|it| core::shows_unread(it.card_unread, it.applied_seq, it.read_here))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiPriorityLift {
    Approval,
    Input,
    Working,
    Unseen,
}

/// [priority::PriorityRow].
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct FfiPriorityRow {
    pub key: String,
    pub needs_person: bool,
    pub is_remote_task: bool,
    pub is_running: bool,
    pub is_unread: bool,
    pub launch_lift: Option<FfiPriorityLift>,
    pub is_settled: bool,
    pub held_settled: Option<bool>,
    pub prompted_at_ms: i64,
}

/// A row that Priority shows: its place in the list that was asked about, and 0 for a request, 1 for work, 2 for news.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct FfiPriorityPlace {
    pub row: u32,
    pub rank: u8,
}

/// The rows that Priority shows, in its order.
#[uniffi::export]
pub fn place_priority_rows(rows: Vec<FfiPriorityRow>) -> Vec<FfiPriorityPlace> {
    let rows: Vec<priority::PriorityRow> = rows
        .into_iter()
        .map(|row| priority::PriorityRow {
            key: row.key,
            needs_person: row.needs_person,
            is_remote_task: row.is_remote_task,
            is_running: row.is_running,
            is_unread: row.is_unread,
            launch_lift: row.launch_lift.map(|lift| match lift {
                FfiPriorityLift::Approval => LaunchLift::Approval,
                FfiPriorityLift::Input => LaunchLift::Input,
                FfiPriorityLift::Working => LaunchLift::Working,
                FfiPriorityLift::Unseen => LaunchLift::Unseen,
            }),
            is_settled: row.is_settled,
            held_settled: row.held_settled,
            prompted_at_ms: row.prompted_at_ms,
        })
        .collect();
    priority::place_priority_rows(&rows)
        .into_iter()
        .map(|(row, rank)| FfiPriorityPlace {
            row: u32::try_from(row).unwrap_or(u32::MAX),
            rank: match rank {
                ThreadPriorityRank::NeedsYou => 0,
                ThreadPriorityRank::Working => 1,
                ThreadPriorityRank::Unread => 2,
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_gets_the_answer_of_each_thread_in_its_order() {
        let news = |card_unread, applied_seq, read_here| FfiThreadNews {
            card_unread,
            applied_seq,
            read_here,
        };
        let threads = vec![
            news(true, 7, Some(7)),
            news(true, 8, Some(7)),
            news(true, 7, None),
            news(false, 8, Some(7)),
        ];
        assert_eq!(threads_show_unread(threads), [false, true, true, false]);
        assert!(threads_show_unread(Vec::new()).is_empty());
    }

    #[test]
    fn commands_carry_the_wire_params_of_the_host() {
        let queue = ReadQueueHandle::new(None);
        let mark = |node: Option<&str>, id: &str| FfiReadMark {
            key: id.into(),
            route: FfiReadRoute {
                host_id: "h".into(),
                node_id: node.map(Into::into),
            },
            machine_name: node.map(|_| "Studio".into()),
            thread_id: id.into(),
            seq: 7,
        };
        queue.note(vec![
            mark(None, "a"),
            mark(Some("m"), "b"),
            mark(Some("m"), "c"),
        ]);
        queue.host_ready("h".into(), "c1".into(), true, true);
        let sent: Vec<(String, serde_json::Value)> = queue
            .next_commands()
            .into_iter()
            .map(|c| (c.method, serde_json::from_str(&c.params_json).unwrap()))
            .collect();
        assert_eq!(
            sent,
            [
                (
                    "mark_read".to_owned(),
                    serde_json::json!({"threadId": "a", "seq": 7})
                ),
                (
                    "mark_read_many".to_owned(),
                    serde_json::json!({
                        "entries": [{"threadId": "b", "seq": 7}, {"threadId": "c", "seq": 7}],
                        "machine": {"nodeId": "m", "name": "Studio"}
                    })
                ),
            ]
        );
        assert_eq!(ReadQueueHandle::new(Some(queue.save())).waiting().len(), 3);
    }
}
