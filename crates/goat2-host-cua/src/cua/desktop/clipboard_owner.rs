//! Same-cell clipboard ownership.
//!
//! Strict input guards refuse paste because a paste inserts whatever the person last copied. A
//! cell may still paste what it copied itself: a copy or cut it sent (from either `screen.app()`
//! or `screen.tab()`), which moved the system clipboard's change counter forward by 1..=4
//! (`MAX_COPY_CHANGE_DELTA`, accommodating multi-representation HTML/RTF/plain-text copies),
//! makes the cell the owner of that settled counter value. A paste is admitted only while the
//! counter still equals the owned value, checked when the guard admits the paste and again right
//! before the paste is sent to the driver. Any other write to the clipboard (the person copying,
//! another app, a later copy by another cell) moves the counter and revokes ownership for good.
//! Only the counter is read, never the clipboard's contents.
//!
//! Platform counters:
//! - macOS: `NSPasteboard.generalPasteboard.changeCount`
//! - Windows: `GetClipboardSequenceNumber()` (`0` -> `None`, fail closed)
//! - Linux: Wayland `ext_data_control_manager_v1` / `zwlr_data_control_manager_v1` selection
//!   counter or X11 `XFixes` `CLIPBOARD` selection-notify counter (`None` when unavailable)
//!
//! Every path that cannot prove ownership fails closed: an unreadable counter, a copy that did not
//! move the counter, a copy that moved it by more than `MAX_COPY_CHANGE_DELTA`, or a new cell.

#[cfg(any(target_os = "linux", all(unix, test)))]
mod linux;

/// Maximum forward clipboard sequence delta accepted for a single guarded copy/cut action
/// (multi-representation writes in browsers, Electron, and office apps can advance the sequence
/// counter up to 4 times during one copy).
pub const MAX_COPY_CHANGE_DELTA: i64 = 4;

/// Reads the system clipboard's change counter.
pub trait PasteboardChangeCount: Send + Sync {
    /// The current counter, or None when this platform or process cannot read it.
    fn change_count(&self) -> Option<i64>;
}

/// The system clipboard of this host (macOS `NSPasteboard.changeCount`, Windows
/// `GetClipboardSequenceNumber()`, Linux Wayland data-control / X11 `XFixes`).
/// Unsupported or headless environments answer `None`, so paste stays refused there.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemPasteboard;

impl PasteboardChangeCount for SystemPasteboard {
    fn change_count(&self) -> Option<i64> {
        system_change_count()
    }
}

#[cfg(target_os = "macos")]
fn system_change_count() -> Option<i64> {
    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const libc::c_char) -> *mut libc::c_void;
        fn sel_registerName(name: *const libc::c_char) -> *mut libc::c_void;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> *mut libc::c_void;
        fn objc_autoreleasePoolPop(pool: *mut libc::c_void);
    }
    // SAFETY: the selectors and signatures match +[NSPasteboard generalPasteboard] (returns a
    // process-lifetime shared object, not an owned or autoreleased new one) and
    // -[NSPasteboard changeCount] (returns NSInteger). Null class or object answers None. The
    // calls run on worker threads without a pool of their own, so they get one, popped on every
    // path because the reads in between never return early out of this block.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let class = objc_getClass(c"NSPasteboard".as_ptr());
        let count = if class.is_null() {
            None
        } else {
            let general = sel_registerName(c"generalPasteboard".as_ptr());
            let change_count = sel_registerName(c"changeCount".as_ptr());
            let get: unsafe extern "C" fn(
                *mut libc::c_void,
                *mut libc::c_void,
            ) -> *mut libc::c_void = std::mem::transmute(objc_msgSend as *const ());
            let read: unsafe extern "C" fn(*mut libc::c_void, *mut libc::c_void) -> isize =
                std::mem::transmute(objc_msgSend as *const ());
            let pasteboard = get(class, general);
            if pasteboard.is_null() {
                None
            } else {
                Some(read(pasteboard, change_count) as i64)
            }
        };
        objc_autoreleasePoolPop(pool);
        count
    }
}

#[cfg(target_os = "windows")]
fn system_change_count() -> Option<i64> {
    // SAFETY: GetClipboardSequenceNumber is a thread-safe read-only query of the window station's
    // clipboard sequence counter; it never opens or reads clipboard contents. Returns 0 when the
    // process lacks WINSTA_ACCESSCLIPBOARD access, which fails closed as None.
    let seq = unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() };
    (seq != 0).then_some(i64::from(seq))
}

#[cfg(target_os = "linux")]
fn system_change_count() -> Option<i64> {
    linux::system_change_count()
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn system_change_count() -> Option<i64> {
    None
}

/// One cell's clipboard ownership. Lives on the cell's tracker, so a new cell starts with none.
#[derive(Debug, Default, Clone)]
pub struct CellClipboard {
    owned: Option<i64>,
    observed: Option<i64>,
}

impl CellClipboard {
    /// Records a fresh counter read taken right before guard admission. A counter that moved
    /// away from the owned value revokes ownership.
    pub fn observe(&mut self, now: Option<i64>) {
        self.observed = now;
        if self.owned.is_some() && self.owned != now {
            self.owned = None;
        }
    }

    /// True when the last observation still equals the counter value this cell's copy wrote.
    pub fn grants_paste(&self) -> bool {
        self.owned.is_some() && self.owned == self.observed
    }

    /// The owned counter value a paste dispatch must still see.
    pub fn owned(&self) -> Option<i64> {
        self.owned
    }

    /// Drops ownership (a copy is about to be sent, or a copy failed).
    pub fn revoke(&mut self) {
        self.owned = None;
    }

    /// Settles a sent copy: ownership only when the counter moved forward by 1..=MAX_COPY_CHANGE_DELTA
    /// from the read taken right before the copy was sent.
    pub fn finish_copy(&mut self, before: Option<i64>, after: Option<i64>) {
        self.owned = match (before, after) {
            (Some(before), Some(after))
                if after > before
                    && before
                        .checked_add(MAX_COPY_CHANGE_DELTA)
                        .is_some_and(|max| after <= max) =>
            {
                Some(after)
            }
            _ => None,
        };
        self.observed = after;
    }
}

/// What the next driver dispatch must do with the clipboard counter. Set by the caller that
/// admitted the input; the dispatch takes it, so a call that never reaches the driver leaves
/// nothing behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardIntent {
    /// A paste admitted on the cell's own copy: send it only while the counter still equals this.
    Paste { owned: i64 },
    /// A copy or cut: read the counter right before sending it.
    Copy,
}

/// The dispatch-time check of a paste admitted on cell ownership.
pub fn paste_still_owned(owned: i64, now: Option<i64>) -> bool {
    now == Some(owned)
}

/// How long a sent copy may take to reach the clipboard, how often the counter is read, and the
/// bounded burst window within which multi-representation writes must quiet down after the first
/// sequence increment.
pub const COPY_SETTLE_TIMEOUT_MS: u64 = 600;
pub const COPY_SETTLE_POLL_MS: u64 = 20;
pub const COPY_BURST_WINDOW_MS: u64 = 100;

/// Reads the counter until it moves away from `before` and stabilizes across one quiet poll within
/// a bounded multi-representation burst window (`COPY_BURST_WINDOW_MS`), or fails closed (`None`)
/// if the counter overflows `MAX_COPY_CHANGE_DELTA`, moves backwards, or is still changing when the
/// burst window or settle deadline expires.
pub async fn settle_copy(counter: &dyn PasteboardChangeCount, before: Option<i64>) -> Option<i64> {
    let before = before?;
    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_millis(COPY_SETTLE_TIMEOUT_MS);
    let mut moved: Option<(i64, tokio::time::Instant)> = None;
    loop {
        let now = counter.change_count()?;
        if now < before {
            return None;
        }
        if now.saturating_sub(before) > MAX_COPY_CHANGE_DELTA {
            return None;
        }
        let t = tokio::time::Instant::now();
        if let Some((prev, first_moved_at)) = moved {
            if now == prev {
                return Some(now);
            }
            let burst_deadline =
                first_moved_at + std::time::Duration::from_millis(COPY_BURST_WINDOW_MS);
            if t >= deadline || t >= burst_deadline {
                // Counter is still moving past the bounded burst window: ambiguous/racing writer.
                return None;
            }
            moved = Some((now, first_moved_at));
        } else if now != before {
            if t >= deadline {
                // Counter moved only at the very deadline without a quiet confirmation poll.
                return None;
            }
            moved = Some((now, t));
        } else if t >= deadline {
            return Some(now);
        }
        tokio::time::sleep(std::time::Duration::from_millis(COPY_SETTLE_POLL_MS)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_cell_owns_nothing() {
        let mut cell = CellClipboard::default();
        cell.observe(Some(10));
        assert!(!cell.grants_paste());
        assert_eq!(cell.owned(), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn system_pasteboard_counter_reads_without_touching_contents() {
        let first = SystemPasteboard
            .change_count()
            .expect("macOS counter readable");
        let second = SystemPasteboard
            .change_count()
            .expect("macOS counter readable");
        assert!(second >= first);
    }

    #[test]
    fn copy_that_did_not_move_the_counter_grants_nothing() {
        let mut cell = CellClipboard::default();
        cell.finish_copy(Some(10), Some(10));
        cell.observe(Some(10));
        assert!(!cell.grants_paste());
    }

    #[test]
    fn copy_that_moved_the_counter_by_one_grants_paste() {
        let mut cell = CellClipboard::default();
        cell.finish_copy(Some(10), Some(11));
        cell.observe(Some(11));
        assert!(cell.grants_paste());
        assert!(paste_still_owned(cell.owned().unwrap(), Some(11)));
    }

    #[test]
    fn copy_racing_another_write_grants_nothing() {
        let mut cell = CellClipboard::default();
        cell.finish_copy(Some(10), Some(15));
        cell.observe(Some(15));
        assert!(!cell.grants_paste());
    }

    #[test]
    fn multi_representation_copy_delta_within_four_grants_paste() {
        for delta in 1..=4 {
            let mut cell = CellClipboard::default();
            cell.finish_copy(Some(10), Some(10 + delta));
            cell.observe(Some(10 + delta));
            assert!(
                cell.grants_paste(),
                "copy delta +{delta} must grant paste ownership"
            );
            assert_eq!(cell.owned(), Some(10 + delta));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn settle_copy_waits_for_multi_representation_writes_to_stabilize() {
        let counter = Scripted(std::sync::Mutex::new(vec![
            Some(10),
            Some(11),
            Some(12),
            Some(12),
        ]));
        assert_eq!(settle_copy(&counter, Some(10)).await, Some(12));
    }

    #[tokio::test(start_paused = true)]
    async fn settle_copy_fails_closed_when_counter_keeps_moving_or_exceeds_delta() {
        // Exceeding MAX_COPY_CHANGE_DELTA (+5) fails closed immediately.
        let overflow = Scripted(std::sync::Mutex::new(vec![Some(10), Some(15)]));
        assert_eq!(settle_copy(&overflow, Some(10)).await, None);

        // Racing writer that moves again after the burst window without quieting fails closed.
        let racing = Scripted(std::sync::Mutex::new(vec![
            Some(11),
            Some(12),
            Some(13),
            Some(14),
            Some(15),
        ]));
        assert_eq!(settle_copy(&racing, Some(10)).await, None);
    }

    #[test]
    fn external_write_after_copy_revokes_for_good() {
        let mut cell = CellClipboard::default();
        cell.finish_copy(Some(10), Some(11));
        cell.observe(Some(12));
        assert!(!cell.grants_paste());
        // The counter never goes back; even a matching later read cannot restore ownership.
        cell.observe(Some(11));
        assert!(!cell.grants_paste());
    }

    #[test]
    fn unreadable_counter_fails_closed() {
        let mut cell = CellClipboard::default();
        cell.finish_copy(None, Some(11));
        cell.observe(Some(11));
        assert!(!cell.grants_paste());
        cell.finish_copy(Some(10), None);
        assert!(!cell.grants_paste());
        let mut owned = CellClipboard::default();
        owned.finish_copy(Some(10), Some(11));
        owned.observe(None);
        assert!(!owned.grants_paste());
        assert!(!paste_still_owned(11, None));
    }

    struct Scripted(std::sync::Mutex<Vec<Option<i64>>>);
    impl PasteboardChangeCount for Scripted {
        fn change_count(&self) -> Option<i64> {
            let mut reads = self.0.lock().unwrap();
            if reads.len() > 1 {
                reads.remove(0)
            } else {
                reads[0]
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn settle_copy_waits_for_a_late_clipboard_write() {
        let counter = Scripted(std::sync::Mutex::new(vec![Some(10), Some(10), Some(11)]));
        assert_eq!(settle_copy(&counter, Some(10)).await, Some(11));
        let stuck = Scripted(std::sync::Mutex::new(vec![Some(10)]));
        assert_eq!(settle_copy(&stuck, Some(10)).await, Some(10));
        assert_eq!(settle_copy(&stuck, None).await, None);
    }
}
