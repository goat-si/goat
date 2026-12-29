//! The item and the opening time of open requests, kept so that the inbox reads them from the log once.
//!
//! A question or an approval of a run names its item (`itemId`), and the item is a line of the thread's log. The inbox is
//! computed again at every status change of any thread, so without this one waiting question cost its thread's whole
//! log each time. After the first look only the lines written since are read, and always the last one: a log that was
//! replaced or cannot be opened must still be reported.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

use goat2_contracts::{
    Epoch, LogEvent, LogLine, RequestId, RequestOpened, ThreadCard, ThreadId, TurnItem,
};
use goat2_host_ports::bot::decisions::request_item;

/// What the log said about one request, up to line `read_to`.
#[derive(Clone, Default)]
struct Found {
    item: Option<Box<TurnItem>>,
    opened_at: Option<String>,
    /// The request's own line was read.
    opened: bool,
    read_to: u64,
}

impl Found {
    fn read(&mut self, request: &RequestOpened, lines: &[LogLine], read_to: u64) {
        let lines = &lines[lines.partition_point(|line| line.seq <= self.read_to)..];
        // Without a run only the lines up to the request count. In a run a later copy of the item replaces it.
        if (request.run_id.is_some() || !self.opened)
            && let Some(done) = request_item(lines, request)
        {
            self.item = Some(Box::new(done.item.clone()));
        }
        let opening = |line: &&LogLine| matches!(&line.event, LogEvent::RequestOpened(o) if o.request_id == request.request_id);
        if !self.opened
            && let Some(line) = lines.iter().find(opening)
        {
            self.opened = true;
            self.opened_at = Some(line.at.clone());
        }
        self.read_to = self.read_to.max(read_to);
    }
}

struct Asked {
    epoch: Epoch,
    requests: HashMap<RequestId, Found>,
}

#[derive(Default)]
pub struct AskedItems(Mutex<HashMap<ThreadId, Asked>>);

/// The count only: questions can hold private text.
impl std::fmt::Debug for AskedItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AskedItems({} threads)", self.lock().len())
    }
}

impl AskedItems {
    fn lock(&self) -> MutexGuard<'_, HashMap<ThreadId, Asked>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Sets `item` and `openedAt` of the `open` requests of `card`'s thread where they are missing and the log has
    /// them. `read` returns the lines after a seq. It runs without the lock, and a failed read keeps nothing.
    pub fn fill<E>(
        &self,
        card: &ThreadCard,
        open: &mut [RequestOpened],
        read: impl FnOnce(u64) -> Result<Vec<LogLine>, E>,
    ) -> Result<(), E> {
        let lacks =
            |r: &RequestOpened| r.item_id.is_some() && r.item.is_none() || r.opened_at.is_none();
        if !open.iter().any(lacks) {
            return Ok(());
        }
        let mut known = match self.lock().get(&card.id) {
            Some(asked) if asked.epoch == card.epoch => asked.requests.clone(),
            _ => HashMap::new(),
        };
        let mut found: HashMap<RequestId, Found> = (open.iter().filter(|r| lacks(r)))
            .map(|r| {
                (
                    r.request_id.clone(),
                    known.remove(&r.request_id).unwrap_or_default(),
                )
            })
            .collect();
        let read_to = found.values().map(|f| f.read_to).min().unwrap_or(0);
        let from = read_to.min(card.applied_seq.saturating_sub(1));
        let lines = read(from)?;
        // The card is older than the read, which leaves out lines this build does not know.
        let read_to = lines
            .last()
            .map_or(0, |line| line.seq)
            .max(card.applied_seq);
        for request in open.iter_mut().filter(|r| lacks(r)) {
            let Some(known) = found.get_mut(&request.request_id) else {
                continue;
            };
            known.read(request, &lines, read_to);
            if request.item.is_none() && request.item_id.is_some() {
                request.item = known.item.clone();
            }
            if request.opened_at.is_none() {
                request.opened_at = known.opened_at.clone();
            }
        }
        let requests = found;
        let epoch = card.epoch.clone();
        self.lock()
            .insert(card.id.clone(), Asked { epoch, requests });
        Ok(())
    }

    /// Drops what is kept for the threads that are not in `cards`.
    pub fn keep(&self, cards: &[ThreadCard]) {
        let ids: HashSet<&ThreadId> = cards.iter().map(|card| &card.id).collect();
        self.lock().retain(|id, _| ids.contains(id));
    }
}

#[cfg(test)]
#[path = "asked_items_tests.rs"]
mod tests;
