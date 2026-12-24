//! The constants table: every timer and limit of this crate with its Go `path:line`, checked by a test.
//!
//! Owner: lane P1-D (net). Ports: the constants of `pen/internal/relay`, `stream`, `traffic` and `pathrace`, and the two
//! uplink replacement defaults the daemon passes to `relay.Uplink` (`pen/internal/daemon/daemon.go`).
//!
//! Each constant is used by the code of this crate; [`TABLE`] lists it with the Go line that defines it and a piece of
//! that line's text. The tests below read the Go source at each cited line and require the text there, and
//! `tests/net_conformance.rs` compares the exported values with `pen/conformance-vectors/host/net-constants.json`, which
//! Go writes from its own packages. A Go change that moves or changes a constant fails one of the two.

use std::time::Duration;

const fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

// pen/internal/wire
/// The relay's per-message cap (`wire.MaxMessage`).
pub const MAX_MESSAGE: usize = 1 << 20;
/// Received bytes between cumulative acks (`wire.AckEvery`).
pub const ACK_EVERY: u64 = 64 << 10;
/// The largest ack a relay accepts (`wire.maxAck`, a JavaScript safe integer).
pub const MAX_ACK: u64 = (1 << 53) - 1;

// pen/internal/relay/conn.go
/// The receive queue cap of a confirmed session; past it the session closes 4408.
pub const MAX_QUEUED: usize = 16 << 20;
/// The receive queue cap until a handshake confirms.
pub const PRE_HANDSHAKE_QUEUED: usize = 1 << 20;

// pen/internal/relay/uplink.go
/// The bound of an uplink's dial and challenge.
pub const AUTH_TIMEOUT: Duration = secs(10);
/// The live sessions one uplink carries; an OPEN past it is refused 4429.
pub const MAX_SESSIONS: usize = 512;
/// The first reconnect delay step.
pub const MIN_BACKOFF: Duration = ms(500);
/// The largest reconnect delay step.
pub const MAX_BACKOFF: Duration = secs(30);
/// An uplink that lasted longer than this starts its next backoff from [`MIN_BACKOFF`].
pub const BACKOFF_RESET_AFTER: Duration = secs(10);
/// An uplink or client socket that hears nothing for this many ping intervals is dead.
pub const SILENCE_FACTOR: u32 = 2;
/// A 4409 step goes back to the start after an uplink held for this many times the ceiling.
pub const REPLACED_RESET_FACTOR: u32 = 2;
/// The bound of one in-band entitlement renewal write.
pub const AUTH_REFRESH_WRITE_TIMEOUT: Duration = secs(10);

// pen/internal/daemon/daemon.go (the values the daemon gives every uplink)
/// The first wait after a 4409.
pub const REPLACED_BACKOFF: Duration = secs(10);
/// The ceiling of the 4409 wait.
pub const REPLACED_MAX_BACKOFF: Duration = secs(60);

// pen/internal/relay/socket.go
/// The keepalive period of uplinks, client sockets and tunnels.
pub const PING_INTERVAL: Duration = secs(30);
/// The read limit of relay, client and tunnel sockets.
pub const RELAY_READ_LIMIT: usize = MAX_MESSAGE + 64;
/// The longest relay close reason kept for messages.
pub const MAX_CLOSE_REASON: usize = 123;
/// The bound of a whole dial race.
pub const DIAL_RACE_TIMEOUT: Duration = secs(15);
/// How long a failed write waits for the socket's own close code before it reports 1006.
pub const CLOSED_WITH_WAIT: Duration = secs(1);

// pen/internal/relay/tunnel.go
/// How long a tunnel without sessions stays open.
pub const TUNNEL_IDLE_CLOSE: Duration = secs(30);
/// How long a relay that refused a tunnel is not probed again.
pub const TUNNEL_UNSUPPORTED_FOR: Duration = secs(3600);
/// A tunnel that heard nothing for this long takes no new session.
pub const TUNNEL_STALE_AFTER: Duration = secs(45);
/// A wall clock that ran this much ahead of the monotonic one means the device slept.
pub const TUNNEL_SLEEP_GAP: Duration = secs(2);
/// How long a probe that failed without a refusal waits before the next one.
pub const TUNNEL_PROBE_RETRY: Duration = PING_INTERVAL;
/// How often an open tries a tunnel that ends as it opens before it takes a socket.
pub const TUNNEL_OPEN_ATTEMPTS: usize = 3;
/// The bound of one write on a tunnel.
pub const TUNNEL_WRITE_TIMEOUT: Duration = secs(10);

// pen/internal/relay/direct.go
/// Unanswered sockets the direct listener holds.
pub const DIRECT_MAX_PENDING: usize = 64;
/// Unanswered sockets from one address.
pub const DIRECT_MAX_PENDING_PER_ADDR: usize = DIRECT_MAX_PENDING / 2;
/// Answered sessions.
pub const DIRECT_MAX_SESSIONS: usize = 512;
/// TCP connections in all.
pub const DIRECT_MAX_CONNS: usize = 1024;
/// TCP connections from one address.
pub const DIRECT_MAX_PER_ADDR: usize = DIRECT_MAX_SESSIONS + DIRECT_MAX_PENDING_PER_ADDR;
/// The bound of an unanswered socket, its HTTP request and its handoff.
pub const DIRECT_PENDING_TIMEOUT: Duration = secs(10);
/// How long an upgraded socket may stay silent before its first message.
pub const DIRECT_FIRST_MESSAGE_TIMEOUT: Duration = secs(3);
/// The idle bound of a direct socket.
pub const DIRECT_IDLE_TIMEOUT: Duration = secs(90);
/// The bound of one write on a direct socket.
pub const DIRECT_WRITE_TIMEOUT: Duration = secs(10);
/// How long a close waits for the peer's close before it cuts the connection.
pub const DIRECT_CLOSE_WAIT: Duration = secs(2);
/// The largest first message of an unanswered socket.
pub const DIRECT_FIRST_MESSAGE: usize = 4096;
/// The listener's WebSocket ping period on an answered session.
pub const DIRECT_PING_INTERVAL: Duration = secs(1);
/// How long non-stalled time an unanswered probe may wait before dead-link RST teardown.
pub const DIRECT_PONG_TIMEOUT: Duration = secs(3);
/// Tick period for the direct-link liveness clock.
pub const DIRECT_LIVENESS_TICK: Duration = ms(500);
/// Monotonic or forward wall jump at or above this is exempted as a local stall.
pub const DIRECT_LIVENESS_STALL_THRESHOLD: Duration = secs(1);
/// Handshake tokens per address.
pub const DIRECT_HANDSHAKE_BURST: u32 = 64;
/// Handshake tokens per second, per address.
pub const DIRECT_HANDSHAKE_RATE: u32 = 16;
/// Handshake tokens in all.
pub const DIRECT_GLOBAL_HANDSHAKE_BURST: u32 = 256;
/// Handshake tokens per second, in all.
pub const DIRECT_GLOBAL_HANDSHAKE_RATE: u32 = 64;
/// Per-address buckets held at once.
pub const DIRECT_MAX_BUCKETS: usize = 1024;

// pen/internal/stream/stream.go
/// The largest DATA payload in one record.
pub const STREAM_MAX_DATA: usize = 65_518;
/// The uncredited DATA a sender may have in flight.
pub const STREAM_WINDOW: usize = 512 << 10;
/// Consumed DATA between CREDITs.
pub const STREAM_CREDIT_EVERY: usize = 64 << 10;
/// Maximum idle duration before unreturned sub-threshold consumed credit flushes.
pub const STREAM_CREDIT_IDLE_FLUSH: Duration = secs(1);

// pen/internal/traffic/window.go
/// One traffic bucket.
pub const TRAFFIC_SPAN: Duration = secs(15 * 60);
/// Buckets in 24 hours.
pub const TRAFFIC_BUCKETS: usize = 96;
/// (member, relay) pairs held at once.
pub const TRAFFIC_MAX_ENTRIES: usize = 512;

// pen/internal/pathrace/pathrace.go & dial_memory.go
/// The relays' wait for the direct candidates.
pub const DIRECT_HEAD_START: Duration = ms(100);
/// Fallback relays' wait for the caller's relays.
pub const FALLBACK_HEAD_START: Duration = ms(250);
/// The caller's later relays' wait for its first relay.
pub const PRIMARY_HEAD_START: Duration = ms(150);
/// Nodes remembered as last won by a relay.
pub const MAX_RELAY_WINNERS: usize = 1024;
/// How long a winning direct candidate/port is remembered per (peer_id, network_fingerprint).
pub const DIAL_MEMORY_TTL: Duration = secs(24 * 3600);
/// Strict entry cap for DialMemory (LRU eviction past this cap).
pub const DIAL_MEMORY_MAX_ENTRIES: usize = 1024;
/// Head start given to a live remembered direct candidate over other direct candidates.
pub const DIAL_MEMORY_HEAD_START: Duration = ms(25);

/// A value in the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    /// A time.
    Duration(Duration),
    /// A count of bytes, sessions, tokens or entries.
    Count(u64),
}

/// One row: the Rust name, its value, the Go line that defines it and a piece of that line's text.
#[derive(Debug, Clone, Copy)]
pub struct Limit {
    /// The Go name (the key in `net-constants.json` for exported ones).
    pub go_name: &'static str,
    /// The value this crate uses.
    pub value: Value,
    /// `path:line` from the repository root.
    pub go: &'static str,
    /// Text that the Go line contains.
    pub go_text: &'static str,
}

const fn d(go_name: &'static str, v: Duration, go: &'static str, go_text: &'static str) -> Limit {
    Limit {
        go_name,
        value: Value::Duration(v),
        go,
        go_text,
    }
}

const fn n(go_name: &'static str, v: u64, go: &'static str, go_text: &'static str) -> Limit {
    Limit {
        go_name,
        value: Value::Count(v),
        go,
        go_text,
    }
}

/// Every timer and limit of this crate, with its Go source.
pub const TABLE: &[Limit] = &[
    n(
        "wire.MaxMessage",
        MAX_MESSAGE as u64,
        "pen/internal/wire/wire.go:56",
        "MaxMessage = 1 << 20",
    ),
    n(
        "wire.AckEvery",
        ACK_EVERY,
        "pen/internal/wire/wire.go:59",
        "AckEvery = 64 << 10",
    ),
    n(
        "wire.maxAck",
        MAX_ACK,
        "pen/internal/wire/wire.go:177",
        "maxAck = 1<<53 - 1",
    ),
    n(
        "relay.MaxQueued",
        MAX_QUEUED as u64,
        "pen/internal/relay/conn.go:51",
        "MaxQueued          = 16 << 20",
    ),
    n(
        "relay.PreHandshakeQueued",
        PRE_HANDSHAKE_QUEUED as u64,
        "pen/internal/relay/conn.go:52",
        "PreHandshakeQueued = 1 << 20",
    ),
    d(
        "relay.AuthTimeout",
        AUTH_TIMEOUT,
        "pen/internal/relay/uplink.go:33",
        "AuthTimeout = 10 * time.Second",
    ),
    n(
        "relay.MaxSessions",
        MAX_SESSIONS as u64,
        "pen/internal/relay/uplink.go:39",
        "MaxSessions = 512",
    ),
    d(
        "relay.Uplink.MinBackoff",
        MIN_BACKOFF,
        "pen/internal/relay/uplink.go:103",
        "MinBackoff: 500 * time.Millisecond",
    ),
    d(
        "relay.Uplink.MaxBackoff",
        MAX_BACKOFF,
        "pen/internal/relay/uplink.go:103",
        "MaxBackoff: 30 * time.Second",
    ),
    d(
        "relay.backoffResetAfter",
        BACKOFF_RESET_AFTER,
        "pen/internal/relay/uplink.go:179",
        "time.Since(start) > 10*time.Second",
    ),
    n(
        "relay.replacedResetFactor",
        REPLACED_RESET_FACTOR as u64,
        "pen/internal/relay/uplink.go:203",
        "lasted > 2*ceiling",
    ),
    n(
        "relay.uplinkSilenceFactor",
        SILENCE_FACTOR as u64,
        "pen/internal/relay/uplink.go:308",
        "time.AfterFunc(2*every",
    ),
    d(
        "relay.authRefreshWriteTimeout",
        AUTH_REFRESH_WRITE_TIMEOUT,
        "pen/internal/relay/uplink.go:557",
        "authRefreshWriteTimeout = 10 * time.Second",
    ),
    d(
        "daemon.DefaultReplacedBackoff",
        REPLACED_BACKOFF,
        "pen/internal/daemon/daemon.go:1000",
        "DefaultReplacedBackoff    = 10 * time.Second",
    ),
    d(
        "daemon.DefaultReplacedMaxBackoff",
        REPLACED_MAX_BACKOFF,
        "pen/internal/daemon/daemon.go:1001",
        "DefaultReplacedMaxBackoff = 60 * time.Second",
    ),
    d(
        "relay.PingInterval",
        PING_INTERVAL,
        "pen/internal/relay/socket.go:22",
        "PingInterval = 30 * time.Second",
    ),
    n(
        "relay.readLimit",
        RELAY_READ_LIMIT as u64,
        "pen/internal/relay/socket.go:112",
        "SetReadLimit(wire.MaxMessage + 64)",
    ),
    n(
        "relay.maxCloseReason",
        MAX_CLOSE_REASON as u64,
        "pen/internal/relay/socket.go:158",
        "maxCloseReason = 123",
    ),
    d(
        "relay.DialRaceTimeout",
        DIAL_RACE_TIMEOUT,
        "pen/internal/relay/socket.go:194",
        "DialRaceTimeout = 15 * time.Second",
    ),
    n(
        "relay.clientSilenceFactor",
        SILENCE_FACTOR as u64,
        "pen/internal/relay/socket.go:531",
        "time.AfterFunc(2*every",
    ),
    d(
        "relay.closedWithWait",
        CLOSED_WITH_WAIT,
        "pen/internal/relay/socket.go:607",
        "time.After(time.Second)",
    ),
    d(
        "relay.TunnelIdleClose",
        TUNNEL_IDLE_CLOSE,
        "pen/internal/relay/tunnel.go:51",
        "TunnelIdleClose      = 30 * time.Second",
    ),
    d(
        "relay.TunnelUnsupportedFor",
        TUNNEL_UNSUPPORTED_FOR,
        "pen/internal/relay/tunnel.go:52",
        "TunnelUnsupportedFor = time.Hour",
    ),
    d(
        "relay.tunnelStaleAfter",
        TUNNEL_STALE_AFTER,
        "pen/internal/relay/tunnel.go:55",
        "tunnelStaleAfter = PingInterval + 15*time.Second",
    ),
    d(
        "relay.tunnelSleepGap",
        TUNNEL_SLEEP_GAP,
        "pen/internal/relay/tunnel.go:56",
        "tunnelSleepGap   = 2 * time.Second",
    ),
    d(
        "relay.tunnelProbeRetry",
        TUNNEL_PROBE_RETRY,
        "pen/internal/relay/tunnel.go:196",
        "time.Now().Add(PingInterval)",
    ),
    n(
        "relay.tunnelOpenAttempts",
        TUNNEL_OPEN_ATTEMPTS as u64,
        "pen/internal/relay/tunnel.go:214",
        "attempt < 3",
    ),
    d(
        "relay.tunnelWriteTimeout",
        TUNNEL_WRITE_TIMEOUT,
        "pen/internal/relay/tunnel.go:453",
        "tunnelWriteTimeout = 10 * time.Second",
    ),
    d(
        "relay.tunnelClosedWithWait",
        CLOSED_WITH_WAIT,
        "pen/internal/relay/tunnel.go:613",
        "time.After(time.Second)",
    ),
    n(
        "relay.DirectMaxPending",
        DIRECT_MAX_PENDING as u64,
        "pen/internal/relay/direct.go:28",
        "DirectMaxPending = 64",
    ),
    n(
        "relay.DirectMaxPendingPerAddr",
        DIRECT_MAX_PENDING_PER_ADDR as u64,
        "pen/internal/relay/direct.go:30",
        "DirectMaxPendingPerAddr = DirectMaxPending / 2",
    ),
    n(
        "relay.DirectMaxSessions",
        DIRECT_MAX_SESSIONS as u64,
        "pen/internal/relay/direct.go:31",
        "DirectMaxSessions       = 512",
    ),
    n(
        "relay.DirectMaxConns",
        DIRECT_MAX_CONNS as u64,
        "pen/internal/relay/direct.go:32",
        "DirectMaxConns          = 1024",
    ),
    n(
        "relay.DirectMaxPerAddr",
        DIRECT_MAX_PER_ADDR as u64,
        "pen/internal/relay/direct.go:33",
        "DirectMaxPerAddr        = DirectMaxSessions + DirectMaxPendingPerAddr",
    ),
    d(
        "relay.DirectPendingTimeout",
        DIRECT_PENDING_TIMEOUT,
        "pen/internal/relay/direct.go:34",
        "DirectPendingTimeout    = 10 * time.Second",
    ),
    d(
        "relay.DirectFirstMessageTimeout",
        DIRECT_FIRST_MESSAGE_TIMEOUT,
        "pen/internal/relay/direct.go:37",
        "DirectFirstMessageTimeout = 3 * time.Second",
    ),
    d(
        "relay.DirectIdleTimeout",
        DIRECT_IDLE_TIMEOUT,
        "pen/internal/relay/direct.go:38",
        "DirectIdleTimeout         = 90 * time.Second",
    ),
    d(
        "relay.DirectWriteTimeout",
        DIRECT_WRITE_TIMEOUT,
        "pen/internal/relay/direct.go:39",
        "DirectWriteTimeout        = 10 * time.Second",
    ),
    d(
        "relay.DirectCloseWait",
        DIRECT_CLOSE_WAIT,
        "pen/internal/relay/direct.go:40",
        "DirectCloseWait           = 2 * time.Second",
    ),
    n(
        "relay.DirectFirstMessage",
        DIRECT_FIRST_MESSAGE as u64,
        "pen/internal/relay/direct.go:41",
        "DirectFirstMessage        = 4096",
    ),
    d(
        "relay.DirectPingInterval",
        DIRECT_PING_INTERVAL,
        "pen/internal/relay/direct.go:47",
        "DirectPingInterval           = 1 * time.Second",
    ),
    d(
        "relay.DirectPongTimeout",
        DIRECT_PONG_TIMEOUT,
        "pen/internal/relay/direct.go:48",
        "DirectPongTimeout            = 3 * time.Second",
    ),
    d(
        "relay.DirectLivenessTick",
        DIRECT_LIVENESS_TICK,
        "pen/internal/relay/direct.go:49",
        "DirectLivenessTick           = 500 * time.Millisecond",
    ),
    d(
        "relay.DirectLivenessStallThreshold",
        DIRECT_LIVENESS_STALL_THRESHOLD,
        "pen/internal/relay/direct.go:50",
        "DirectLivenessStallThreshold = 1 * time.Second",
    ),
    n(
        "relay.DirectHandshakeBurst",
        DIRECT_HANDSHAKE_BURST as u64,
        "pen/internal/relay/direct.go:59",
        "DirectHandshakeBurst       = 64",
    ),
    n(
        "relay.DirectHandshakeRate",
        DIRECT_HANDSHAKE_RATE as u64,
        "pen/internal/relay/direct.go:60",
        "DirectHandshakeRate        = 16",
    ),
    n(
        "relay.DirectGlobalHandshakeBurst",
        DIRECT_GLOBAL_HANDSHAKE_BURST as u64,
        "pen/internal/relay/direct.go:61",
        "DirectGlobalHandshakeBurst = 256",
    ),
    n(
        "relay.DirectGlobalHandshakeRate",
        DIRECT_GLOBAL_HANDSHAKE_RATE as u64,
        "pen/internal/relay/direct.go:62",
        "DirectGlobalHandshakeRate  = 64",
    ),
    n(
        "relay.directMaxBuckets",
        DIRECT_MAX_BUCKETS as u64,
        "pen/internal/relay/direct.go:65",
        "directMaxBuckets = 1024",
    ),
    n(
        "relay.directPendingReadLimit",
        DIRECT_FIRST_MESSAGE as u64,
        "pen/internal/relay/direct.go:352",
        "ws.SetReadLimit(DirectFirstMessage)",
    ),
    n(
        "relay.directAnsweredReadLimit",
        MAX_MESSAGE as u64,
        "pen/internal/relay/direct.go:665",
        "c.ws.SetReadLimit(wire.MaxMessage)",
    ),
    n(
        "stream.MaxData",
        STREAM_MAX_DATA as u64,
        "pen/internal/stream/stream.go:25",
        "MaxData = 65518",
    ),
    n(
        "stream.Window",
        STREAM_WINDOW as u64,
        "pen/internal/stream/stream.go:27",
        "Window = 512 << 10",
    ),
    n(
        "stream.CreditEvery",
        STREAM_CREDIT_EVERY as u64,
        "pen/internal/stream/stream.go:29",
        "CreditEvery = 64 << 10",
    ),
    d(
        "stream.CreditIdleFlush",
        STREAM_CREDIT_IDLE_FLUSH,
        "pen/internal/stream/stream.go:32",
        "CreditIdleFlush = 1 * time.Second",
    ),
    d(
        "traffic.Span",
        TRAFFIC_SPAN,
        "pen/internal/traffic/window.go:15",
        "Span = 15 * time.Minute",
    ),
    n(
        "traffic.Buckets",
        TRAFFIC_BUCKETS as u64,
        "pen/internal/traffic/window.go:17",
        "Buckets = int64(24 * time.Hour / Span)",
    ),
    n(
        "traffic.MaxEntries",
        TRAFFIC_MAX_ENTRIES as u64,
        "pen/internal/traffic/window.go:19",
        "MaxEntries = 512",
    ),
    d(
        "pathrace.DirectHeadStart",
        DIRECT_HEAD_START,
        "pen/internal/pathrace/pathrace.go:61",
        "defaultDirectHeadStart = 100 * time.Millisecond",
    ),
    d(
        "pathrace.FallbackHeadStart",
        FALLBACK_HEAD_START,
        "pen/internal/pathrace/pathrace.go:71",
        "defaultFallbackHeadStart = 250 * time.Millisecond",
    ),
    d(
        "pathrace.PrimaryHeadStart",
        PRIMARY_HEAD_START,
        "pen/internal/pathrace/pathrace.go:81",
        "defaultPrimaryHeadStart = 150 * time.Millisecond",
    ),
    n(
        "pathrace.maxRelayWinners",
        MAX_RELAY_WINNERS as u64,
        "pen/internal/pathrace/pathrace.go:122",
        "maxRelayWinners = 1024",
    ),
    d(
        "pathrace.DialMemoryTTL",
        DIAL_MEMORY_TTL,
        "pen/internal/pathrace/dial_memory.go:14",
        "DialMemoryTTL = 24 * time.Hour",
    ),
    n(
        "pathrace.DialMemoryMaxEntries",
        DIAL_MEMORY_MAX_ENTRIES as u64,
        "pen/internal/pathrace/dial_memory.go:17",
        "DialMemoryMaxEntries = 1024",
    ),
    d(
        "pathrace.DialMemoryHeadStart",
        DIAL_MEMORY_HEAD_START,
        "pen/internal/pathrace/dial_memory.go:20",
        "defaultDialMemoryHeadStart = 25 * time.Millisecond",
    ),
];

/// The row for a Go name.
pub fn lookup(go_name: &str) -> Option<&'static Limit> {
    TABLE.iter().find(|l| l.go_name == go_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn every_row_cites_the_go_line_that_defines_it() {
        let mut problems = Vec::new();
        for row in TABLE {
            let (path, line) = row.go.rsplit_once(':').expect("path:line");
            let line: usize = line.parse().expect("line number");
            let src = std::fs::read_to_string(repo_root().join(path))
                .unwrap_or_else(|e| panic!("read {path}: {e}"));
            let text = src.lines().nth(line - 1).unwrap_or_default();
            if !text.contains(row.go_text) {
                problems.push(format!(
                    "{} at {}: {:?} not in {:?}",
                    row.go_name,
                    row.go,
                    row.go_text,
                    text.trim()
                ));
            }
        }
        assert!(
            problems.is_empty(),
            "the constants table drifted from Go:\n{}",
            problems.join("\n")
        );
    }

    #[test]
    fn the_table_has_one_row_per_go_name() {
        let mut seen = HashSet::new();
        for row in TABLE {
            assert!(seen.insert(row.go_name), "{} twice", row.go_name);
        }
    }

    #[test]
    fn derived_values_follow_go_s_arithmetic() {
        // Go: Buckets = int64(24 * time.Hour / Span); tunnelStaleAfter = PingInterval + 15*time.Second.
        assert_eq!(TRAFFIC_BUCKETS as u64, (24 * 3600) / TRAFFIC_SPAN.as_secs());
        assert_eq!(TUNNEL_STALE_AFTER, PING_INTERVAL + Duration::from_secs(15));
        assert_eq!(DIRECT_MAX_PER_ADDR, 512 + 32);
        // The 4409 step resets after an uplink lasted 2 * ceiling: 120 s with the daemon's defaults.
        assert_eq!(
            REPLACED_MAX_BACKOFF * REPLACED_RESET_FACTOR,
            Duration::from_secs(120)
        );
        // The watchdog of uplinks and client sockets is twice the ping interval.
        assert_eq!(PING_INTERVAL * SILENCE_FACTOR, Duration::from_secs(60));
    }
}
