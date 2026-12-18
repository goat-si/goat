//! Waits on the wall clock, so a laptop sleep counts: the monotonic timer pauses while the machine sleeps, and the
//! next slice sees the jump. Also Go's `time.Duration.String` for log lines.
//!
//! Ports `pen/internal/daemon/wallsleep.go` (`wallSleepSlice`, `wallTime`, `waitUntilWall`).
//!
//! Owner: lane P2-G (account), part `local`.

use std::time::{Duration, SystemTime};

use tokio::sync::Notify;

use crate::runtime::StopSignal;

/// `wallSleepSlice`: how often a wait re-reads the wall clock.
pub const WALL_SLEEP_SLICE: Duration = Duration::from_secs(5);

/// What ended a [`wait_until_wall`] (Go's 0 to 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WallWait {
    /// 0: the context (here the daemon's stop) ended.
    Stopped,
    /// 1: the first channel.
    First,
    /// 2: the second channel.
    Second,
    /// 3: the delay elapsed on the wall clock.
    Elapsed,
}

/// `b.Sub(a)` on wall readings, in signed nanoseconds.
pub(crate) fn wall_sub(b: SystemTime, a: SystemTime) -> i128 {
    match b.duration_since(a) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    }
}

fn nanos(n: i128) -> Duration {
    Duration::from_nanos(u64::try_from(n.max(0)).unwrap_or(u64::MAX))
}

async fn notified(n: Option<&Notify>) {
    match n {
        Some(n) => n.notified().await,
        None => std::future::pending().await,
    }
}

/// `waitUntilWall`: waits until the wall clock (`now`) has moved `delay` on, in slices of `slice`, unless `stop`, `ch1`
/// or `ch2` comes first. A [`Notify`] keeps one pending wake, as Go's one-slot channels do.
pub async fn wait_until_wall(
    stop: &mut StopSignal,
    delay: Duration,
    slice: Duration,
    now: &(dyn Fn() -> SystemTime + Send + Sync),
    ch1: Option<&Notify>,
    ch2: Option<&Notify>,
) -> WallWait {
    let deadline = now() + delay;
    loop {
        let remain = wall_sub(deadline, now());
        if remain <= 0 {
            return WallWait::Elapsed;
        }
        let step = nanos(remain).min(slice);
        tokio::select! {
            _ = stop.stopped() => return WallWait::Stopped,
            () = notified(ch1) => return WallWait::First,
            () = notified(ch2) => return WallWait::Second,
            () = tokio::time::sleep(step) => {}
        }
    }
}

fn frac(v: u128, prec: u32, out: &mut String) -> u128 {
    let p = 10u128.pow(prec);
    let mut digits = format!("{:0width$}", v % p, width = prec as usize);
    while digits.ends_with('0') {
        digits.pop();
    }
    if !digits.is_empty() {
        out.push('.');
        out.push_str(&digits);
    }
    v / p
}

/// Go's `time.Duration.String` (`1.5s`, `10ms`, `1m0s`, `2h0m3.25s`).
pub fn go_duration(d: Duration) -> String {
    let u = d.as_nanos();
    if u == 0 {
        return "0s".into();
    }
    if u < 1_000_000_000 {
        let (prec, unit) = match u {
            0..1_000 => (0, "ns"),
            1_000..1_000_000 => (3, "\u{b5}s"),
            _ => (6, "ms"),
        };
        let mut f = String::new();
        let whole = frac(u, prec, &mut f);
        return format!("{whole}{f}{unit}");
    }
    let mut f = String::new();
    let secs = frac(u, 9, &mut f);
    let mut out = format!("{}{f}s", secs % 60);
    let mins = secs / 60;
    if mins > 0 {
        out = format!("{}m{out}", mins % 60);
        let hours = mins / 60;
        if hours > 0 {
            out = format!("{hours}h{out}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn durations_print_as_go() {
        for (d, s) in [
            (Duration::from_secs(10), "10s"),
            (Duration::from_millis(50), "50ms"),
            (Duration::from_millis(1500), "1.5s"),
            (Duration::from_secs(300), "5m0s"),
            (Duration::from_secs(7203), "2h0m3s"),
            (Duration::from_micros(1500), "1.5ms"),
            (Duration::from_nanos(1500), "1.5\u{b5}s"),
            (Duration::from_nanos(7), "7ns"),
            (Duration::ZERO, "0s"),
        ] {
            assert_eq!(go_duration(d), s);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_wall_jump_ends_the_wait_at_the_next_slice() {
        let bus = crate::runtime::Bus::default();
        let mut stop = bus.stop_signal();
        let wall = Arc::new(Mutex::new(
            SystemTime::UNIX_EPOCH + Duration::from_secs(1000),
        ));
        let w = Arc::clone(&wall);
        let now = move || *w.lock().unwrap();
        let start = tokio::time::Instant::now();
        let waiter = {
            let now = now.clone();
            tokio::spawn(async move {
                wait_until_wall(
                    &mut stop,
                    Duration::from_secs(60),
                    WALL_SLEEP_SLICE,
                    &now,
                    None,
                    None,
                )
                .await
            })
        };
        tokio::task::yield_now().await;
        // The machine "sleeps" 61 s of wall time while the monotonic clock moves 1 s.
        tokio::time::advance(Duration::from_secs(1)).await;
        *wall.lock().unwrap() += Duration::from_secs(61);
        assert_eq!(waiter.await.unwrap(), WallWait::Elapsed);
        assert!(start.elapsed() <= WALL_SLEEP_SLICE);
        let n = Notify::new();
        n.notify_one();
        let mut stop = bus.stop_signal();
        let r = wait_until_wall(
            &mut stop,
            Duration::from_secs(60),
            WALL_SLEEP_SLICE,
            &now,
            None,
            Some(&n),
        )
        .await;
        assert_eq!(r, WallWait::Second);
    }
}
