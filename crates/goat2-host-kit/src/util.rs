//! Small shared helpers.

/// RFC 3339 UTC timestamp with milliseconds.
pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// `ms` since the Unix epoch as RFC 3339 (UTC, milliseconds); the epoch for an out-of-range value.
pub fn rfc3339_from_ms(ms: u64) -> String {
    let ms = i64::try_from(ms).unwrap_or(0);
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// A new random id with a readable prefix, such as `run_1f0c...`.
pub fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", uuid::Uuid::new_v4().simple())
}

/// 32 random bytes as lowercase hex, for bearer tokens.
pub fn new_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A stable 128-bit hex digest of the parts (FNV-1a, two seeds). Used for ids derived from an
/// idempotency key, so a retry after a restart lands on the same record.
pub fn stable_id(parts: &[&str]) -> String {
    let mut out = String::with_capacity(32);
    for seed in [0xcbf2_9ce4_8422_2325u64, 0x8422_2325_cbf2_9ce4u64] {
        let mut h = seed;
        for part in parts {
            for b in part.bytes().chain(std::iter::once(0xff)) {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        out.push_str(&format!("{h:016x}"));
    }
    out
}

/// Constant-time, length-hiding string comparison for authentication tokens.
/// Rejects empty expected tokens.
pub fn token_eq(a: &str, b: &str) -> bool {
    crate::http_guard::constant_time_token_eq(a, b)
}

/// The one older file a capped log keeps: `<path>.1`.
pub fn older_log(path: &std::path::Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    name.into()
}

/// Make room in a capped log (`path` holding `len` bytes, plus one older `<path>.1`) for a
/// record of `add` bytes before it is written, so neither file ever goes over `max`
/// (the desktop RotatingLogFile's rules). `Ok(true)`: the current file was moved to `.1`, or
/// removed when it was already over the cap (a file from before this rule), and the caller
/// reopens it empty. `Ok(false)`: the record fits. An error (the record alone is larger than
/// the cap, or the rotation failed) means the caller writes nothing: a log that cannot rotate
/// stops instead of growing. An older file over the cap is removed too.
pub fn make_log_room(
    path: &std::path::Path,
    len: u64,
    add: u64,
    max: u64,
) -> std::io::Result<bool> {
    use std::io::{Error, ErrorKind};
    if add > max {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "the log record is larger than the log's cap",
        ));
    }
    let gone = |r: std::io::Result<()>| match r {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    let older = older_log(path);
    if std::fs::metadata(&older).is_ok_and(|m| m.len() > max) {
        gone(std::fs::remove_file(&older))?;
    }
    if len.saturating_add(add) <= max {
        return Ok(false);
    }
    if len > max {
        gone(std::fs::remove_file(path))?;
    } else {
        // A log deleted from outside (NotFound) just starts again.
        gone(std::fs::rename(path, &older))?;
    }
    Ok(true)
}

/// Keep at most `max` UTF-16 units at the end of `text`, cutting between characters (a
/// surrogate pair is never split: if the cut falls inside one, the whole pair goes). `units` is
/// `text`'s length in UTF-16 units. Returns the units dropped from the front.
pub fn keep_utf16_tail(text: &mut String, units: u64, max: u64) -> u64 {
    let (cut, dropped) = utf16_tail(text, units, max);
    text.drain(..cut);
    dropped
}

/// Where the last `max` UTF-16 units of `text` (`units` long) begin: the byte index and the units
/// before it, cut between characters as [keep_utf16_tail] does.
pub fn utf16_tail(text: &str, units: u64, max: u64) -> (usize, u64) {
    if units <= max {
        return (0, 0);
    }
    let drop = units - max;
    let mut dropped = 0u64;
    for (at, c) in text.char_indices() {
        if dropped >= drop {
            return (at, dropped);
        }
        dropped += c.len_utf16() as u64;
    }
    (text.len(), units)
}

/// A `command_output` tail may grow this far past its limit before it is cut back, so a stream
/// past the limit is not cut (and moved) on every small append; what is sent is always sliced to
/// the limit.
pub fn command_tail_slack() -> u64 {
    goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64 / 4
}

/// A tokio interval whose first tick comes one `period` from now (`tokio::time::interval` ticks
/// at once): a maintenance loop started with the host does no work at start-up (P4-B).
pub fn interval_after(period: std::time::Duration) -> tokio::time::Interval {
    tokio::time::interval_at(tokio::time::Instant::now() + period, period)
}

/// A periodic loop that costs nothing while it has no work (P4-B 0 Hz idle): [Self::tick] parks
/// on `wake` with no timer armed while `busy()` is false, and ticks every `period` while it is
/// true, the first tick one `period` after the work appeared. Whoever adds work calls
/// `wake.notify_one()`; a wake that comes before the loop parks is kept, so none is lost, and a
/// stray wake only makes the loop check `busy()` again.
pub struct GatedInterval {
    period: std::time::Duration,
    wake: std::sync::Arc<tokio::sync::Notify>,
    interval: Option<tokio::time::Interval>,
}

impl GatedInterval {
    pub fn new(period: std::time::Duration, wake: std::sync::Arc<tokio::sync::Notify>) -> Self {
        Self {
            period,
            wake,
            interval: None,
        }
    }

    /// The next tick while `busy()` holds; parks (0 wake-ups) while it does not.
    pub async fn tick(&mut self, busy: impl Fn() -> bool) {
        loop {
            if !busy() {
                self.interval = None;
                self.wake.notified().await;
                continue;
            }
            let period = self.period;
            let interval = self.interval.get_or_insert_with(|| {
                let mut interval = interval_after(period);
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                interval
            });
            interval.tick().await;
            return;
        }
    }
}

#[cfg(test)]
mod gated_interval_tests {
    use super::GatedInterval;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    /// Idle: no wake-up in a minute of paused time (which jumps to every armed timer). Work
    /// added with a wake: ticks every period, the first one period later. Work gone: parks again
    /// after at most one more tick.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn an_idle_gated_interval_never_wakes() {
        let wake = Arc::new(tokio::sync::Notify::new());
        let busy = Arc::new(AtomicBool::new(false));
        let ticks = Arc::new(AtomicUsize::new(0));
        let task = {
            let (wake, busy, ticks) = (wake.clone(), busy.clone(), ticks.clone());
            tokio::spawn(async move {
                let mut every = GatedInterval::new(Duration::from_secs(2), wake);
                loop {
                    every.tick(|| busy.load(Ordering::SeqCst)).await;
                    ticks.fetch_add(1, Ordering::SeqCst);
                }
            })
        };
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(ticks.load(Ordering::SeqCst), 0, "idle: no wake-ups");

        busy.store(true, Ordering::SeqCst);
        wake.notify_one();
        tokio::time::sleep(Duration::from_millis(1_900)).await;
        assert_eq!(
            ticks.load(Ordering::SeqCst),
            0,
            "the first tick waits one period"
        );
        tokio::time::sleep(Duration::from_millis(8_200)).await;
        assert_eq!(
            ticks.load(Ordering::SeqCst),
            5,
            "one tick per period while busy"
        );

        busy.store(false, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(2)).await;
        let stopped = ticks.load(Ordering::SeqCst);
        assert!(
            stopped <= 6,
            "at most one tick after the work is gone: {stopped}"
        );
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert_eq!(ticks.load(Ordering::SeqCst), stopped, "idle again: parked");

        // A wake sent while the loop is not parked yet is kept: work added between its check and
        // its park still starts the ticks.
        busy.store(true, Ordering::SeqCst);
        wake.notify_one();
        tokio::time::sleep(Duration::from_millis(2_100)).await;
        assert_eq!(ticks.load(Ordering::SeqCst), stopped + 1, "woken again");
        task.abort();
    }

    /// A stray wake with no work only makes the loop check again; it never ticks.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn a_wake_without_work_does_not_tick() {
        let wake = Arc::new(tokio::sync::Notify::new());
        let ticks = Arc::new(AtomicUsize::new(0));
        let task = {
            let (wake, ticks) = (wake.clone(), ticks.clone());
            tokio::spawn(async move {
                let mut every = GatedInterval::new(Duration::from_secs(2), wake);
                loop {
                    every.tick(|| false).await;
                    ticks.fetch_add(1, Ordering::SeqCst);
                }
            })
        };
        for _ in 0..10 {
            wake.notify_one();
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        assert_eq!(ticks.load(Ordering::SeqCst), 0);
        task.abort();
    }
}

#[cfg(test)]
mod tail_tests {
    use super::keep_utf16_tail;

    #[test]
    fn a_tail_keeps_the_last_units_and_never_splits_a_pair() {
        let mut text = "ab😀cd".to_owned(); // 6 units: a b (😀 = 2) c d
        assert_eq!(keep_utf16_tail(&mut text, 6, 6), 0);
        assert_eq!(text, "ab😀cd");
        assert_eq!(keep_utf16_tail(&mut text, 6, 4), 2);
        assert_eq!(text, "😀cd");
        // A cut inside the pair drops the whole pair.
        assert_eq!(keep_utf16_tail(&mut text, 4, 3), 2);
        assert_eq!(text, "cd");
        assert_eq!(keep_utf16_tail(&mut text, 2, 0), 2);
        assert_eq!(text, "");
    }
}
