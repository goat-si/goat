//! The wake check: every 5 s the wall clock is compared with the awake clock (which stops while the machine sleeps);
//! when the wall clock ran more than 10 s ahead, the machine slept, its sockets are likely dead, and every uplink
//! redials at once instead of waiting out the silence deadline. A forward wall clock step over 10 s (an NTP
//! correction) looks the same and costs one redial.
//!
//! Owner: lane P2-C (links). Ports \`pen/internal/daemon/wake.go\`. The other steps Go takes on a wake (the
//! entitlement refresh poke, forgetting relay winners, the direct address kick) belong to P2-G, P2-D and P2-F; they
//! follow [\`super::Links::wakes\`].

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use super::Links;
use crate::runtime::Core;
use crate::runtime::bus::StopSignal;

/// How often the clocks are compared (Go's 5 s ticker).
pub const WAKE_POLL: Duration = Duration::from_secs(5);
/// \`wakeJump\`: how far the wall clock may run ahead of the awake clock between two checks.
pub const WAKE_JUMP: Duration = Duration::from_secs(10);

/// How long the machine slept between two readings, when the wall clock ran more than [\`WAKE_JUMP\`] ahead of the
/// awake clock (\`wall - awake > wakeJump\`); a wall clock set back never counts.
pub fn slept(
    last_wall: SystemTime,
    wall: SystemTime,
    last_awake: Instant,
    awake: Instant,
) -> Option<Duration> {
    let wall_ns = match wall.duration_since(last_wall) {
        Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(i128::MAX),
        Err(e) => -i128::try_from(e.duration().as_nanos()).unwrap_or(i128::MAX),
    };
    let awake_ns =
        i128::try_from(awake.saturating_duration_since(last_awake).as_nanos()).unwrap_or(i128::MAX);
    let slept = wall_ns - awake_ns;
    let jump = i128::try_from(WAKE_JUMP.as_nanos()).unwrap_or(i128::MAX);
    (slept > jump).then(|| Duration::from_nanos(u64::try_from(slept).unwrap_or(u64::MAX)))
}

/// \`wakeLoop\` on the links' clock (sleeps, awake reading \`now\`, wall reading \`wall\`).
pub(super) async fn wake_loop(links: Arc<Links>, core: Arc<Core>, mut stop: StopSignal) {
    let clock = Arc::clone(&links.opts.clock);
    let (mut last_wall, mut last_awake) = (clock.wall(), clock.now());
    loop {
        tokio::select! {
            () = clock.sleep(WAKE_POLL) => {}
            _ = stop.stopped() => return,
        }
        let (wall, awake) = (clock.wall(), clock.now());
        if let Some(d) = slept(last_wall, wall, last_awake, awake) {
            core.log(&format!(
                "woke after about {} asleep; redialing the relays",
                super::go_secs(d)
            ));
            links.redial_uplinks(&core);
            links.wakes.send_modify(|n| *n += 1);
        }
        (last_wall, last_awake) = (wall, awake);
        links.wake_ticks.send_modify(|n| *n += 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_wall_clock_more_than_ten_seconds_ahead_is_a_sleep() {
        let (w, a) = (
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_000),
            Instant::now(),
        );
        let s = |wall: u64, awake: u64| {
            slept(
                w,
                w + Duration::from_secs(wall),
                a,
                a + Duration::from_secs(awake),
            )
        };
        assert_eq!(s(5, 5), None, "a normal tick");
        assert_eq!(s(15, 5), None, "exactly 10 s ahead is not a sleep");
        assert_eq!(s(16, 5), Some(Duration::from_secs(11)));
        assert_eq!(s(65, 5), Some(Duration::from_secs(60)));
        // a wall clock set back
        assert_eq!(
            slept(
                w,
                w - Duration::from_secs(60),
                a,
                a + Duration::from_secs(5)
            ),
            None
        );
        // an awake clock that ran ahead of the wall clock
        assert_eq!(s(5, 30), None);
    }
}
