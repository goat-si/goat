# Pen node catch-up and orphaned pipes (lane PEN-NODE)

## Goal

After an app or runtime update, this machine's Pen node runs the goat2-pen the host ships, so every peer service
stream goes through the node's `service.dial` (PERF-P1-01, #4338) instead of one `goat2-pen pipe` process per stream.
The host says once when the node is behind. A `goat2-pen pipe` whose starter is gone exits promptly.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `593c34c5c4`.

- Reported (coordinator, 2026-12-08): on the owner's Mac (Nightly 20261207.5) goat2-host had 44 `goat2-pen pipe`
  children. The launchd node `si.goat.goat2.pen` ran a hand build from `~/.local/bin` that predates `service.dial`;
  the app update replaced the bundled goat2-pen but not that node. Pointing the job at the bundled binary by hand took
  the pipes from 44 to 0.
- Observed (a second Mac, read-only status query): its launchd node had run for over a day and reported no `version`
  and no `service.dial/1` feature. Its host had 26 pipe children.
- Inferred from code: the supervisor's "restart an older external node" path (`crates/goat2-host/src/pen_supervisor.rs`
  at `593c34c5c4`, `pen_needs_upgrade`) never fired. The status op carried no `version`
  (`pen/internal/daemon/control.go` Status), and the path skipped every node with a launchd or systemd service. Had it
  fired, op `stop` would have left Pen's `down` marker, and the supervisor would then have stayed in standby with Pen down.
- GOAT 1 did not manage the node's version. Its server registered with whatever `pen` the person installed
  (`apps/server/src/pen/PenRegistrar.ts:52-110` @ `916b5ccc1b2`). Its launchd code notes the bootstrap-after-bootout
  race (`apps/server/src/cloud/bootService.ts:298-303`).

## Decisions

- Pen's status op answers `version` (contract "Status"). The host decides staleness this way: an older version wins.
  With no comparable version (older nodes, hand builds), a missing `service.dial/1` makes the node stale. An
  unversioned bundled build never replaces anything.
- For a service-managed node (default folder only), the host edits only the program of the existing plist or unit. It
  keeps a definition that already reaches the bundled file, prefers a `~/.local/bin` link to that file, and otherwise
  uses the bundled path. It then restarts the node: `kickstart -k`, or bootout, bootstrap with retries, and kickstart.
  On Linux the host runs `systemctl --user daemon-reload` and then `restart`. Definitions with other arguments are
  left alone. The host never adds a job: `docs/design/os-side-effects.md` OS-BACKGROUND row and the allowlist were
  updated.
- An unmanaged node gets SIGTERM at the pid its status reported, then the supervisor starts the bundled goat2-pen.
  SIGTERM writes no `down` marker, so a person's own `goat2-pen down` landing at the same moment keeps Pen down.
  The first draft sent op `stop` and removed the marker afterwards; review round 1 found that this raced
  `goat2-pen down` (P1). A node that still answers after the graceful stop time is an error. Windows nodes are
  reported and left alone. The host restarts the node at most once per supervisor.
- If loading the new program fails (launchd bootstrap after all retries, or systemd daemon-reload or restart), the
  definition goes back to the program it ran and that program starts again (review round 1, P1). A missing target
  is refused before anything changes.
- Review round 2 (two P1s, fixed without a third round, as the owner's review rule allows): a manager's success is
  not proof that Pen came up, so after each restart the host waits up to 20 s for a node other than the old pid to
  answer status, and restores the earlier program when none does. `goat2-pen down` with no node running now writes
  the down marker too, so a `down` that lands between the host's SIGTERM and its spawn keeps Pen down
  (`TestDownWithNothingRunningLeavesTheDownMarker`, red before the change).
- Dev stays separate: channel labels, unit names and binaries are per channel (`si.goat.goat2.dev.pen`,
  `goat2-dev-pen`).
- Diagnostics: `HostDiagnosticsSnapshot.penNode` shows the latest problem, the host log gets one `pen_node` warning
  per new problem, and `pen_dial` warns once per run when a node answers `unknown op` to `service.dial`.
- Orphaned pipes: `goat2-pen pipe` checks every 250 ms whether anything can still read its stdout (poll POLLHUP or
  POLLERR). When nothing can, it ends its session and exits, during the dial and while spliced. Parent-pid watching was
  rejected because `ssh -f` and ControlPersist background ssh and reparent a ProxyCommand that is still in use.

## Branches / commits

Branch `goat2_fix_stale_pen_node` (worktree created by GOAT). The PR link is added when it opens.

## Proof

Observed on a lane Mac, using scratch data folders and scratch Pen homes under the GOAT scratch folder, a local plain
relay, node a on the new goat2-pen, and node b on the pre-#4338 goat2-pen (`af110f8cab^`):

- Node b before: status had no `version` and no `service.dial/1`. A scratch host whose bundled goat2-pen was
  unversioned left the node alone. `pen_dial` logged its one warning.
- The same host binary with a versioned bundled goat2-pen: within 20 s node b ran as the host's child with
  `version` 0.1.0-nightly.20261208.9 and `service.dial/1`. No `down` marker was left. The host's
  `goat2-pen pipe` children were 0, and the host log has one `pen_node` warning.
  Rerun after the round 1 fixes (SIGTERM path) on a fresh scratch mesh: same result, the old node's process is gone
  and no `down` marker exists.
- Orphan during a stalled dial: a parent started the exact pipe toward a relay that accepts and never answers, and the
  parent was killed with SIGKILL. The old pipe lived 14.9 s and the new one 0.14 s. A plain kill after the stream was
  ready ended both builds at once, because stdin EOF reaches them.
- Red first: `TestPipeExitsWhenNothingReadsItsOutput` failed on the old code (still running 5 s after its reader
  closed) and passes now; 50/50 runs passed with a busy loop on every core.
- Go: `go vet ./...` and `go test ./...` in pen/ pass except
  `TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure`, which also fails on the unchanged baseline on this Mac
  (it needs more than 4 MiB of socket buffer to fill).
- Rust: unit tests for `pen_node`, including a real `plutil` round trip, which caught that `-replace` with an index
  inserts into an array. Also the supervisor tests (a node without `service.dial` is replaced, its `down` marker
  removed, and the problem reported) and the diagnostics test. The existing real-node e2e
  (`pen_dial::e2e_tests`, run with the new goat2-pen) passes. clippy `-D warnings` is clean on goat2-host-mesh,
  goat2-host-diagnostics and goat2-host, and `pnpm check:ratchets` passes.
- `pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once` hangs on this Mac on the unchanged baseline
  too (a 1 MB write into a socketpair whose other end is read only after shutdown); it was skipped here.

NOT RUN: a launchd restart of the real `si.goat.goat2.pen` job by the host (the owner's node; the coordinator already
repointed it by hand), the systemd path on a Linux machine, and Windows.

## Open

- Which short-lived process spawned the bursts of about 20 orphaned pipes on the owner's Mac is not identified
  (reported only; the pipes were gone before this lane started). Whatever the starter is, the pipe now exits once
  nothing reads its output.
