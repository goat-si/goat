# host-kit loopback port rebind flake (macOS)

## Goal
`net::tests::the_port_binds_again_while_the_closed_connection_lingers` in `crates/goat2-host-kit` passes every
full-suite run on macOS, and a restarted host gets its port back even while the old host's children still run,
without weakening the linger-rebind contract the test proves.

## Baseline & Audit Evidence
- Baseline `origin/goat2` c7c64a0787 (Linux runs) and 199bc56269 (macOS runs), 2026-12-10.
- Reported (Wave F verification, #4865): the test flaked with AddrInUse in 3 of 8 full-suite runs; passes alone.
- Observed, Linux x86_64: 0/20 failures plain, 0/20 under CPU load. Linux sets SOCK_CLOEXEC atomically, and the
  server's lingering TIME_WAIT keeps the port's bind bucket, so nothing takes the port.
- Observed, macOS 26.6 arm64 (`net.inet.tcp.randomize_ports=0`, ephemeral range 49152-65535, msl 15000):
  full suite 3/20 failures, `net::tests` alone 0/20; with a diagnostic rebind 2/20 parallel, 0/20 with
  `--test-threads=1`. At one failure `netstat -anv` showed a live bound-only `tcp46 *.<port> CLOSED` socket
  (SO_REUSEADDR, owned by the test process) after the test had dropped all its sockets, beside the expected
  TIME_WAIT of the server side.
- Inferred from code: tokio 1.54.1 `TcpSocket::new_v4/v6` calls socket2 0.6.5 `Socket::new`, which on macOS
  sets FD_CLOEXEC in a second call after `socket()` (socket2 `src/socket.rs` `set_common_flags`). A child
  spawned on another thread in between (the keep_awake and staging tests spawn through
  `goat2_engine_api::spawn_guard::spawn_locked`) inherits the guard or listener socket and keeps the port bound
  after the test closes it. `spawn_guard` already closes this gap for pipes and socketpairs.

## Decision
`crates/goat2-host-kit/src/net.rs` makes every socket of `bind_exclusive` (unix guards and listener, Windows
listener) inside `spawn_guard::create_locked`. Production benefits too: the host's listener can no longer leak
into an agent or helper spawned through `spawn_locked` during startup. The rebind test is unchanged; a new test
holds `spawn_locked` on another thread and proves `bind_exclusive` cannot make its sockets until the spawn ends
(failed before the fix, passes after).

## Proof
Branch `goat2_fix-host-kit-port-rebind-flake`.
- macOS at 54ba509b06: full suite 20/20, `net::tests` 20/20, clippy `-D warnings` exit 0 (pre-fix 3/20 failures on the same machine).
- Linux: `net::tests` 20/20, full suite with `--skip swap_exchange` 20/20, `cargo fmt --all -- --check`,
  `cargo check --workspace --all-targets --locked`, `cargo clippy -p goat2-host-kit --all-targets --locked -- -D warnings` exit 0.
- Independent review (Codex gpt-6.1-terra xhigh): no P0/P1. P2/P3 on the new test (readiness signal before the
  300 ms wait, bounded final join) fixed forward in the follow-up commit.

## Open
- Spawns outside `spawn_guard` can still inherit a socket (the `unlocked-spawns-and-pipes` ratchet counts them).
- Accepted connections: mio 1.2.5 `accept` on macOS also sets CLOEXEC in a second call, so a connection accepted
  while a child spawns can leak into it (keeps a client connection open, does not block the port). Follow-up.
- Unrelated, pre-existing: two `swap_exchange::unix_impl::tests` (#5031) fail on Linux hosts with umask 0002 and
  coarse timestamps; tracked separately by the coordinator.

NOT RUN: Windows build and tests (bind path changed by inspection only); CI.
