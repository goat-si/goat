//! The order in which a phone connection writes its queued frames (SN-H2b).
//!
//! A phone reads slowly, and the limit on unconfirmed bytes ([super::flow_marks]) holds its queue for it. With one
//! queue a thread the person opened waited until the whole card sync before it was read. A phone connection therefore
//! has two: the frames of the threads it opened (their subscriptions, pages and backfills, the result of a sent
//! message, the heartbeat) and everything else. The writer takes the first queue first. Once it wrote
//! [EXCLUSIVE_BYTES] from it while other frames waited, the other queue gets a share, so neither side starves.
//!
//! Each queue is its own [Tx]: its byte counts, its cap and its drain signal hold for that queue alone, because they
//! read positions in one first-in, first-out queue. Order inside a queue never changes. Any other connection has one
//! queue.

use super::*;

/// Thread frames written ahead of waiting frames before those get their share. A thread's first page fits.
pub(super) const EXCLUSIVE_BYTES: usize = 256 * 1024;
/// After that the other queue gets one byte for each this many bytes of thread frames.
const THREAD_BYTES_PER_OTHER: usize = 3;
/// The least a frame of the other queue takes off its share (a preview frame counts no bytes in the queue).
const MIN_CHARGE: usize = 1024;

struct Lane {
    tx: Tx,
    rx: mpsc::UnboundedReceiver<Outgoing>,
}

impl Lane {
    fn new(cap: usize) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            tx: Tx::new(tx, cap),
            rx,
        }
    }
}

pub(super) struct Lanes {
    /// Thread frames; only on a phone's connection.
    threads: Option<Lane>,
    rest: Lane,
    /// Thread bytes taken in a row while other frames waited.
    ahead: usize,
    /// Bytes the other queue may take next; negative after a frame larger than its share.
    share: isize,
}

impl Lanes {
    pub(super) fn new(cap: usize, phone: bool) -> Self {
        Self {
            threads: phone.then(|| Lane::new(cap)),
            rest: Lane::new(cap),
            ahead: 0,
            share: 0,
        }
    }

    pub(super) fn tx(&self) -> Tx {
        self.rest.tx.clone()
    }

    /// The queue of thread frames: the one queue when this is no phone.
    pub(super) fn thread_tx(&self) -> Tx {
        self.threads.as_ref().unwrap_or(&self.rest).tx.clone()
    }

    /// The next frame to write, and the queue it is released from once written. Dropping the future loses no frame:
    /// nothing is awaited after one was taken.
    pub(super) async fn next(&mut self) -> Option<(Outgoing, &Tx)> {
        let Some(threads) = self.threads.as_mut() else {
            return self.rest.rx.recv().await.map(|out| (out, &self.rest.tx));
        };
        if self.share > 0
            && let Ok(out) = self.rest.rx.try_recv()
        {
            self.share = self
                .share
                .saturating_sub_unsigned(out.len().max(MIN_CHARGE));
            return Some((out, &self.rest.tx));
        }
        tokio::select! {
            biased;
            Some(out) = threads.rx.recv() => {
                if self.rest.rx.is_empty() {
                    (self.ahead, self.share) = (0, 0);
                } else if !out.retired() {
                    self.ahead = self.ahead.saturating_add(out.len());
                    if self.ahead > EXCLUSIVE_BYTES {
                        self.share = self.share.saturating_add_unsigned(out.len().div_ceil(THREAD_BYTES_PER_OTHER));
                    }
                }
                Some((out, &threads.tx))
            }
            Some(out) = self.rest.rx.recv() => {
                (self.ahead, self.share) = (0, 0);
                Some((out, &self.rest.tx))
            }
            else => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KB: usize = 1024;

    fn queue(tx: &Tx, name: char, bytes: usize) {
        enqueue(tx, Outgoing::text(name.to_string().repeat(bytes)));
    }

    /// Takes every queued frame: the first letter of each, and its bytes.
    async fn written(lanes: &mut Lanes) -> Vec<(char, usize)> {
        let mut all = Vec::new();
        while let Some(Some((out, tx))) = futures_util::FutureExt::now_or_never(lanes.next()) {
            // tokio lets a task take only so many messages before it yields.
            tokio::task::yield_now().await;
            let len = out.len();
            tx.release(len);
            all.push((out.into_text().chars().next().unwrap(), len));
        }
        all
    }

    fn names(written: &[(char, usize)]) -> String {
        written.iter().map(|(name, _)| name).collect()
    }

    #[tokio::test]
    async fn thread_frames_go_first_and_each_queue_keeps_its_order() {
        let mut lanes = Lanes::new(KB * KB, true);
        let (rest, threads) = (lanes.tx(), lanes.thread_tx());
        for (tx, name) in [(&rest, 'a'), (&threads, 't'), (&rest, 'b'), (&threads, 'u')] {
            queue(tx, name, KB);
        }
        assert_eq!(names(&written(&mut lanes).await), "tuab");
    }

    #[tokio::test]
    async fn a_connection_that_is_no_phone_has_one_queue() {
        let mut lanes = Lanes::new(KB * KB, false);
        let (rest, threads) = (lanes.tx(), lanes.thread_tx());
        for (tx, name) in [(&rest, 'a'), (&threads, 't'), (&rest, 'b')] {
            queue(tx, name, KB);
        }
        assert_eq!(names(&written(&mut lanes).await), "atb");
        assert!(Arc::ptr_eq(&rest.queued, &threads.queued));
    }

    #[tokio::test]
    async fn a_busy_thread_leaves_waiting_frames_a_quarter_after_its_first_page() {
        let mut lanes = Lanes::new(64 * KB * KB, true);
        let (rest, threads) = (lanes.tx(), lanes.thread_tx());
        for _ in 0..256 {
            queue(&threads, 't', 16 * KB);
            queue(&rest, 'c', 2 * KB);
        }
        let written = written(&mut lanes).await;
        let first_card = written.iter().position(|(name, _)| *name == 'c').unwrap();
        let page: usize = written[..first_card].iter().map(|(_, len)| len).sum();
        assert!(
            (EXCLUSIVE_BYTES..EXCLUSIVE_BYTES + 32 * KB).contains(&page),
            "{page}"
        );
        // From there on: one byte in four, as long as both have frames.
        let window = &written[first_card..first_card + 150];
        let bytes = |name| {
            window
                .iter()
                .filter(|(n, _)| *n == name)
                .map(|(_, len)| len)
                .sum::<usize>()
        };
        let share = bytes('c') as f64 / (bytes('c') + bytes('t')) as f64;
        assert!((0.2..0.3).contains(&share), "{share}");
        assert_eq!(written.len(), 512, "nothing is lost");
    }

    #[tokio::test]
    async fn large_waiting_frames_do_not_overtake_small_thread_frames_past_their_share() {
        let mut lanes = Lanes::new(64 * KB * KB, true);
        let (rest, threads) = (lanes.tx(), lanes.thread_tx());
        for _ in 0..1024 {
            queue(&threads, 't', KB);
        }
        for _ in 0..64 {
            queue(&rest, 'c', 32 * KB);
        }
        let written = written(&mut lanes).await;
        // 768 KiB of thread frames follow the first 256: a third of that and the frame it ends in.
        let last_thread = written.iter().rposition(|(name, _)| *name == 't').unwrap();
        let cards = names(&written[..last_thread]).matches('c').count() * 32;
        assert!((224..=288).contains(&cards), "{cards} KiB");
    }

    #[tokio::test]
    async fn a_thread_that_was_idle_gets_its_whole_page_ahead_again() {
        let mut lanes = Lanes::new(64 * KB * KB, true);
        let (rest, threads) = (lanes.tx(), lanes.thread_tx());
        for _ in 0..40 {
            queue(&threads, 't', 16 * KB);
        }
        queue(&rest, 'c', KB);
        queue(&rest, 'c', KB);
        written(&mut lanes).await;
        for _ in 0..8 {
            queue(&rest, 'c', KB);
            queue(&threads, 't', 16 * KB);
        }
        assert_eq!(names(&written(&mut lanes).await), "ttttttttcccccccc");
    }

    #[tokio::test]
    async fn a_thread_subscription_does_not_wait_for_the_other_queue_to_drain() {
        use futures_util::FutureExt as _;
        let lanes = Lanes::new(8 * KB, true);
        let (rest, threads) = (lanes.tx(), lanes.thread_tx());
        queue(&rest, 'c', 8 * KB);
        assert!(
            threads
                .for_subscription()
                .wait_drained()
                .now_or_never()
                .is_some()
        );
        assert!(
            rest.for_subscription()
                .wait_drained()
                .now_or_never()
                .is_none()
        );
        // Nor is a thread's frame dropped because the cards filled their queue.
        let sub = threads.for_subscription();
        queue(&sub, 't', 6 * KB);
        assert!(!sub.behind());
    }
}
