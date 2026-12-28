//! The order of settled threads and of the threads in a project section, as on desktop: `sortSettledSidebarThreads` in
//! `apps/web/src/sidebar/sidebarProjects.ts`. Both sides run `tests/fixtures/thread-order.json`.

use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadOrder {
    LastActivity,
    Created,
}

/// What places a thread. Times are None when the card has none or one that cannot be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderedThread {
    pub id: String,
    pub created_ms: Option<i64>,
    pub updated_ms: Option<i64>,
}

/// The places of `threads` in their order. Threads without any time come last, in the order they came in.
pub fn order_threads(threads: &[OrderedThread], order: ThreadOrder) -> Vec<usize> {
    let time = |thread: &OrderedThread| match order {
        ThreadOrder::LastActivity => thread.updated_ms,
        ThreadOrder::Created => thread.created_ms.or(thread.updated_ms),
    };
    let mut places: Vec<usize> = (0..threads.len()).collect();
    places.sort_by(|a, b| {
        let (a, b) = (&threads[*a], &threads[*b]);
        match (time(a), time(b)) {
            (None, None) => Ordering::Equal,
            (at, bt) => (bt, b.updated_ms)
                .cmp(&(at, a.updated_ms))
                .then_with(|| a.id.cmp(&b.id)),
        }
    });
    places
}
