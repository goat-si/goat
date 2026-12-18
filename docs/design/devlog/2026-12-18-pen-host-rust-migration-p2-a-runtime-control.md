# Pen host Rust migration, P2-A: runtime, control socket and the daemon half of the switch

## Goal

Lane P2-A of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2", P2-A row; "Host opt-in
switch contract"; D5, D6, D7a, D9, D10; T3), on top of [P2-0](./2026-12-18-pen-host-rust-migration-p2-0-scaffold.md).
It ships the first Rust Pen daemon: `goat2-pen-rust up --foreground` runs a node from a Go-compatible home, serves the
control socket with Go's framing, limits and error shapes, and implements the daemon half of the host switch that P1-C
shipped the client half of (`continue`, the `impl` marker, `impl_unverified`, `impl.yield`). It also fixes the
contracts lanes P2-B to P2-F attach to (daemon core, event bus, op registry, mesh commit, relay and direct boards), and
ports the `up`, `down`, `ls` and `identity` verbs. Class C4 (control protocol, persisted security state, host switch).

## Baseline & Audit Evidence

Baseline: `goat2` at `ccac1f19f1` (#6298, P2-0), 2026-12-18.

- Observed: `goat2-pen-node` holds only owner doc comments; `goat2-pen-cli` answers `up --foreground`, `down`, `ls`,
  `identity` with `pen: <verb> is not supported by goat2-pen-rust yet` (exit 2).
- Observed: the proto crate already has every reply type P2-A writes (`Status` with `impl` first, `CompactStatus`,
  `LsReply<M>`, `WatchLine`, `Snapshot::line(rust_impl)`, `STOP_LINE`, `IMPL_UNVERIFIED`, `side_effect_free`,
  `unknown_op`, `error_line`, `classify`, `GO_OPS`, `holder::*`), and the store has the D7a probe
  (`account_state::check_home`, `check_view`, `check_merge`), locks, `MeshFile::{load, found}` and the PQ marker.
- Observed (Go): `handleControl` reads one line of at most 64 KiB within 10 s, bounds each write to 5 s, holds 512
  slots and closes a connection over the cap at once (`pen/internal/daemon/control.go:185-290`); `stop` writes `down`
  before it answers `{"ok":true}` (`:335-342,437-438`); `watch.snapshot` caps 8 watchers and closes one 16 lines behind
  (`snapshot.go:53-127`).
- Observed (Go): with `--zero-relay-anonymous` (the host's default) and no account, `startUplinks` halts as
  `anonymous` and lists the configured relays with that state (`daemon.go:821-870,1039-1088`, `account.go:956-968`).
  D7a refuses every signed-in home, so a P2-A node with the gate on never opens an uplink.
- Observed (P1-C): the client sends exactly `{"op":"status","continue":true}\n`, reads one line under 64 KiB within 2 s,
  treats bytes after its LF as a mismatch, and treats any `impl.yield` answer without `error` as success; the Rust daemon
  answers `{"t":"yielding"}` (P1-C devlog, Decision 1; `crates/goat2-mesh/src/pen/control.rs:70-150`).

## Plan

Files (all within the lane's scope): `crates/goat2-pen-node/src/{lib.rs, runtime/**, control/**}`, `tests/**`;
`crates/goat2-pen-cli/src/verbs/{mod.rs, common.rs, up.rs, down.rs, ls.rs, identity.rs, yield_cmd.rs}`, `tests/**`;
this devlog. No manifest, lock, proto, store, mesh, host or Go change. Every new file stays well under 850 lines.

### Daemon core (`runtime/`)

- `Options` (`options.rs`): home, channel, log sink, ready callback, clock, `zero_relay_anonymous`,
  `strict_relay_entitlement`, the PQ mode in force, the direct request from `GOAT2_PEN_DIRECT`, and `ControlLimits`
  (conn cap 512, request 10 s, write 5 s; tests lower them as Go's package variables do).
- Start order (`start.rs`, D7a first): `preflight(channel, dir)` refuses the other channel's default home (pure path
  check) and then runs `goat2_pen_store::account_state::check_home` on the folder before the CLI opens the home, takes
  any lock, writes any file or opens the socket; a refusal exits 1 naming the file. `up` then saves `pq-require` for
  `--require-pq` and computes the mode with `goat2_pen_proto::pq::up_policy` (explicit `GOAT2_PEN_PQ` wins). Ports
  `ConfigError`/`CheckConfig` (`shared.go:196-212`) over `goat2_pen_proto::tokens::invite::valid_relay_list`.
- `Core` (`core.rs`, shared as `Arc<Core>`): identity (node id, sign/noise keys, fingerprint), home, options, and the
  boards below. Lock rule: only `std::sync` locks, never held across `.await`; readers take an `Arc` snapshot and
  release at once, so a network wait never holds a view lock. Lock order when nested: mesh, relays, direct, watchers.
- Mesh (`mesh.rs`): `MeshCell` holds `Arc<MeshState { file: MeshFile, view: Arc<View> }>`. `Core::view()` is a clone of
  the `Arc<View>`. `Core::commit_mesh(f)` is the single writer P2-B uses: runs a synchronous closure on a copy, runs the
  D7a transition check (`check_view`) on the result, saves with the store's guard, swaps the state and publishes; a
  refused transition is not committed and puts the node in the fail-closed state.
- Event bus (`bus.rs`): `tokio::sync::broadcast` of `Event { ViewChanged{gen}, Revoked{node_ids}, LinkChanged,
  FailClosed{reason}, Shutdown{reason} }` plus a `watch` channel of the stop reason for cheap waits. A lagging subscriber
  resyncs from `Core` (documented contract).
- Relay board (`relays.rs`): slots (url, uplink, source, rtt) and the halt reason, the `status`/`snapshot` projections
  of `relayStates`, `uplinkState`, `publishRelaysLocked`, and a `LinkDriver` trait P2-C implements. P2-A runs the
  zero-relay gate: closed (gate on, no account, `ReachPolicy` false) halts as `anonymous` with the configured relays
  listed; no relays gives `stopped` and `[]`; an open gate with relays and no driver refuses the start
  (`relay uplinks are not supported by goat2-pen-rust yet`), never a fake `connecting`.
- Direct board (`direct.rs`): the `directStatus` projection P2-F drives; default `off`/`off`. When `GOAT2_PEN_DIRECT` asks
  for a listener, P2-A reports Go's `failed` state with a reason naming the missing listener (Go's state for a listener
  that cannot start; the node keeps running).
- Fail-closed (`failclosed.rs`, D7a): one-way state with a reason; stops relay admission (board halted as
  `fail-closed`), publishes `FailClosed`, and the control server then serves only `status` (with a Rust-only trailing
  `failClosed` reason), `stop` and `impl.yield`. A `signout.pending` check before the first uplink and every second
  (`signout.go:12-46`) enters it until P2-G.
- `Daemon` (`daemon.rs`): `Daemon::new` loads identity, config (`CheckConfig`), mesh (`ErrNoIdentity` text kept);
  `run(shutdown)`: `daemon.lock` (`a pen daemon is already running for this state directory`), bind `control.sock`
  (removed first, 0600 / user DACL), sign-out check, `daemon.json`, log cap, uplinks, serve, `Ready`; ends on
  `stop`, `impl.yield`, SIGINT/SIGTERM; removes `control.sock` and `daemon.json`. `logcap.rs` ports `capLog`.

### Control socket (`control/`)

- `listener.rs`: Unix `tokio::net::UnixListener`; Windows a `socket2` AF_UNIX listener with each connection bridged to a
  tokio duplex by two threads (as `goat2-mesh`'s client bridge), both 0600 / user DACL via `goat2_pen_store::dirs::restrict_file`.
- `conn.rs`: one request line of at most 64 KiB (LF counted) within the request timeout; each write bounded; `clientGone`.
- `server.rs`: accept loop with the slot semaphore (over the cap: close at once), per-connection handler in Go's order:
  bound-op line, decode (`{"error":"bad request"}`), the switch, the fail-closed gate, the registry.
- Switch: `status` with `continue:true` on a fresh connection answers `CompactStatus` (`impl` first, `version`, `pid`,
  `features`; asserted under 4 KiB) and reads exactly one more line under the same limits on that connection, which runs
  verified (its own `continue` is ignored). Unverified connections get `IMPL_UNVERIFIED` for every op except
  `side_effect_free` ones, checked before the registry, so unregistered side-effect ops are refused the same way.
  `impl.yield` answers `{"t":"yielding"}` and stops without `down`; `stop` writes `down`, answers `{"ok":true}`, stops.
- `registry.rs`: `Registry` of `OpSpec { effect: ReadOnly | SideEffect, handler: Arc<dyn OpHandler> }` keyed by op;
  `OpHandler::serve(OpCall) -> BoxFuture` gets the core, the decoded request, the raw line and the connection, so P2-B..F
  add ops without touching the server. Unregistered: Go's `unknown op "<op>"` (D9). Bound-invite lines go to a bound slot
  (P2-G) and otherwise answer `unknown op` for the decoded op.
- `status.rs`: `status` (Go fields; `features` omitted while Rust implements none of Go's, D9), `ls` (`LsReply` with a
  Go-order `Member` serializer, `trafficReading: 1` as Go), compact status.
- `watch.rs`: `watch` (unbounded watchers, 16-line backlog) and `watch.snapshot` (8 watchers, close at 16 behind, every
  frame `impl` first via `Snapshot::line(true)`), both fed from the core's publish.

### CLI verbs

- `common.rs`: Go `flag` parsing (`-x`/`--x`, `=value`, bools, repeats, flags after positionals, `--`, `-h` and Go's
  `PrintDefaults` text), `fail`, `openState`, `nodeNameFromHost`, `envBool`, daemon options from the environment,
  `short`, `sanitizeQRLabel`, a blocking checked control connection (the P1-C check line, then the request), `localView`.
- `up.rs`: D6 refusal first (unchanged), then flags, D7a preflight, open home, left marker, identity, `startConfig`,
  `CheckConfig`, found mesh (with `--owner`), PQ marker, the daemon on a tokio runtime with SIGINT/SIGTERM, the inherited
  ready descriptor (`GOAT2_PEN_READY_FD`), Go's refused-start rule for `--service` (exit 0).
- `down.rs`: no daemon: write `down`, `pen is not running`; else check the implementation on the connection (a Go daemon is
  refused, exit 1), `stop` on that verified connection, wait up to 10 s for the pid, `stopped pen` or `still stopping`.
- `ls.rs`: daemon over a verified connection, offline view when none answers, `--json` (two-space indent as
  `MarshalIndent`), the text table (tabwriter rules), `--watch` (`--until-revoked` waits for P2-B's `Resolve`).
- `identity.rs`: Go's verb (`EnsureIdentityUnless(left)`), text and `--json`.
- `yield_cmd.rs`: the existing `yield` dispatch moved out of `mod.rs`, behaviour unchanged.

### Tests (proof)

- Node (`crates/goat2-pen-node/tests/`): continue handshake (compact, `impl` first, < 4 KiB, one more line, nothing after
  it); every op of `GO_OPS` and the holder ops that is not read-only, plus unknown ops and bound-invite lines, refused
  `impl_unverified` on an unverified connection with no effect (no `down`, daemon still serving); verified unknown op is
  Go's text; `impl.yield` from an unverified connection stops the daemon with no `down`; `stop` needs verification and
  writes `down`; D7a: each listed file refuses the start before `daemon.lock`, `control.sock` or any write (folder
  listing unchanged); fail-closed on `signout.pending`; slot cap (lowered cap: one over is closed, a freed slot serves
  again) and the request deadline; snapshot cap 8; a second daemon on one home is refused by `daemon.lock`;
  `commit_mesh` accept and D7a refusal.
- CLI (`crates/goat2-pen-cli/tests/`): T3 differential against the Go oracle: Go and Rust daemons in scratch homes with the
  same flags and environment (`--name`, a relay list, `HOSTKEYS=none`, `SSH_USER=none`, direct off, scratch `HOME`),
  each started with a ready pipe and waited for before any deadline (AGENTS.md fake-child rule); `status`, `ls`,
  `watch` first line and `watch.snapshot` first frame compared by key sets and types, deterministic values equal, the
  only allowed differences the Rust-only additions (`impl`, absent `features` per D9); `ls --json` (daemon and offline),
  `identity --json` and `down` output of the two CLIs compared the same way; `up` without `--foreground` still exits 2.
  The existing `t2_go_oracle` and `control.rs` tests unchanged.

Gates: `cargo test --locked -p goat2-pen-node -p goat2-pen-cli`; `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli
--all-targets -- -D warnings`; `cargo fmt --all --check`; `python3 scripts/check-layers.py` and `--manifests`;
`pnpm check:ratchets`; `node scripts/check-discipline.ts`; `git diff --check`.

## Decisions (after the plan audit)

The plan audit (below) found five P1 gaps; the build closes each in P2-A's files:

1. **Revoke and fail-closed are enforced, not only announced.** Every live handle (a P2-D session, a P2-F listener, a
   P2-E stream) registers with the admission gate, `Core::admit` (`runtime/hub.rs`), under the same lock that
   publishes a view and that enters the fail-closed state, as Go's `register` and `viewChanged` share `d.mu`
   (`pen/internal/daemon/daemon.go:1280-1360`). A new view sweeps the handles it no longer keeps; the fail-closed state
   takes all of them and ends every watch stream; both close them after the lock is released and only then emit the
   bus event. A registration after the fact is refused (`AdmitError::FailClosed`, `NotMember`, `Stopping`).
2. **The mesh writer keeps Go's save-failure rule** (`runtime/mesh.rs`). `Core::commit_mesh` judges a copy's freshly
   computed view with `check_view`, saves with the store's guard (the union with mesh.json under the state lock), and a
   D7a refusal from either commits nothing and fails the node closed. Any other save failure keeps the change in memory
   and published (received revocations take effect), returns `save_error` so the sync is not acknowledged, shows it in
   `ls` (`saveError`) and is retried every minute (`daemon.go:1245-1277`). `self_key` is restored on every commit. A
   commit sequence keeps an older view from overwriting a newer one, and close callbacks never run under the writer lock.
3. **Owned connections with a separate dial pool** (`control/conn.rs`). A handler owns its `ControlConn`: the buffered
   reader (pipelined bytes reach a holder or a stream), the bounded writer, the control slot. `into_parts` moves the
   slot to a long-lived holder (P2-E's registration keeps it until drained); `take_dial_slot` takes a slot of the
   512-slot dial pool and frees the control slot before any network work (`servicedial.go:113-135`).
4. **Lanes attach through `Lane` / `Install`** (`runtime/install.rs`): control ops (P2-A's six and duplicates refused),
   the bound-invite handler, the link driver, the invite book and other reach policies, traffic and session sources,
   advertised features (D9) and tasks that start once the socket serves and are drained on stop. The integrator adds one
   `daemon.install(&lane)` line to `goat2-pen-cli`'s `up`.
5. **Go's reach rule** (`runtime/reach.rs`): a signed-out node may open uplinks when it is a member and its view has
   another member, or a reach policy says so (P2-A's default reads the live invites of the loaded `offers.json`);
   `StrictRelayEntitlement` keeps the gate closed (D7a refuses every entitlement); `--zero-relay-anonymous=false` opens
   it. A closed gate halts as `anonymous` and lists the configured relays (none listed: still `anonymous`). An open gate
   with configured relays and no P2-C driver refuses the start before `daemon.lock` (`goat2-pen-rust cannot open relay
   uplinks yet ...`), and fails the node closed if it opens while running; it never reports a fake `connecting`.

Wire deviations from Go, all Rust-only additions the host already tolerates (`crates/goat2-mesh/src/pen/control.rs`
parses only `impl`, `version`, `pid`, `features`; `pen_lan.rs` reads `direct` failures): `"impl":"rust"` first in
`status` and every `watch.snapshot` frame; `features` absent from `status` while no installed lane serves one of Go's
features, and `[]` in the compact reply (D9); `failClosed` as the last `status` member and `fail-closed` as the uplink
state only while the node is failed closed (a failed-closed node lists no relay, like Go's non-gate halts); a node asked
for a direct listener (`GOAT2_PEN_DIRECT`) reports Go's `failed` state in the requested mode with a reason naming the
missing listener, until P2-F. The `impl.yield` answer is `{"t":"yielding"}`. Shutdown also ends a connection still
waiting for its request line (Go's `ctx` does the same through `wg.Wait`).

`CheckConfig` calls the proto crate's `valid_relay_list` (Go's `ValidRelays` is `mesh.ValidRelayList`), so P2-C's
`ValidRelays` / `CleanRelays` stay P2-C's. The `awake` clock is ported (`runtime/awake.rs`) for P2-C's wake check.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/f2e4beb1` | P2-A thread | runtime, control, `up`/`down`/`ls`/`identity`, tests, this entry | see PR (2026-12-18) |

## Verification Proofs

On `goat/f2e4beb1`, base `ccac1f19f1` (macOS, Go 1.27.4 oracle built from this checkout):

- `cargo test --locked -p goat2-pen-node -p goat2-pen-cli` -> exit 0 on the final head: node lib 7, `tests/switch.rs` 5,
  `tests/lanes.rs` 6, `tests/failclosed.rs` 7; CLI lib 7, `tests/control.rs` 3 and `tests/oracle.rs` (`t2_go_oracle`)
  unchanged and green, `tests/checked_client.rs` 2, `tests/t3_control.rs` 3.
- T3 (`t3_go_and_rust_serve_the_same_home_alike`): one home founded by Go with an owner record, plus Go's own `hostkeys`
  record (host key, login user), then served by Rust from a copy; a verified `status` equals the plain one; byte-equal
  `status` (pid masked; Rust `impl` removed, Go `features` removed), `ls`, first `watch` line (`at` masked), first
  `watch.snapshot` frame (Rust `impl` removed), `unknown op` and `bad request` answers; byte-equal CLI output and exit
  codes for `ls`, `ls --json` (daemon and offline), `identity`, `identity --json`, `down` (`stopped pen`) and
  `down` with no daemon; the Rust CLI refuses the Go daemon (exit 1).
- Rollback (`rollback_yield_then_go_on_the_same_home`): `goat2-pen-rust yield` stops the Rust daemon with no `down`
  marker and Go starts on the same home. D7a through the binary: `entitlement.token` refuses `up --foreground` (also
  with `--require-pq`) with exit 1 naming the file, the home's names, bytes and modes unchanged; a start that needs
  uplinks is refused before any socket.
- Switch (`tests/switch.rs`): compact reply under 4 KiB with exactly `impl`, `version`, `pid`, `features`; one more
  request then the connection ends; a repeated `continue` on a verified connection is a full status; 56+ side-effect
  ops of `GO_OPS`, the holder ops, `bogus`, `""` and five bound-invite line shapes refused `impl_unverified` with no
  effect; verified unknown and bound ops get Go's `unknown op`; `impl.yield` stops without `down`; `stop` writes it.
- Lanes, limits, D7a, fail-closed (`tests/lanes.rs`, `tests/failclosed.rs`): a test lane's op (verified only), feature
  and task (drained by the stop itself, the drain bound raised to 60 s so a hang would fail); dial hand-over with
  pipelined bytes, control slot cap 1 (over the cap closed at once, freed slot serves), dial pool cap, snapshot cap; the
  gate with and without a link driver and with strict entitlement; every D7a presence file and a signed-in
  `account_state.json` refused by `preflight` and `Daemon::new` with the folder unchanged; commit with sweep of an
  admitted handle, save failure kept in memory then retried, lock-on refused with mesh.json unchanged and the node failed
  closed; `signout.pending` fails the node closed (handles closed, snapshot stream ended, only `status`, `stop`,
  `impl.yield`); shutdown closes admitted handles.
- Windows, through the route `.github/workflows/ci.yml` documents for these crates (`gh workflow run ci.yml --ref
  goat/f2e4beb1 -f lane=windows`), run 50201063730 on `c9f1b5dfd4`: Windows cross-lint (`cargo xwin clippy --target
  x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings`, so every Windows-only path of this lane compiles
  and is lint-clean), Windows Pen tests (native: the `goat2-pen-*` crates' tests, `goat2-pen-cli` building
  `goat2-pen-node`, and the host switch tests) and Windows unit tests -> success. The later commits change only
  `cfg(unix)` tests and this entry. NOT RUN: the node's own integration tests on native Windows (they are
  `cfg(unix)`, and the job does not list `goat2-pen-node`, Open Gap 4), so the bridge's runtime paths are not exercised
  end to end there.
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings` and `cargo fmt --all --check`
  -> exit 0.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata ... | python3 scripts/check-layers.py` -> `ok, 73
  crates, 0 without a layer, 0 layer violations`. `pnpm check:ratchets` -> exit 0, `rust-file-lines-over-1000` 132 / 134
  (largest new file `crates/goat2-pen-cli/src/verbs/common.rs`, 641 lines). `node scripts/check-discipline.ts` -> 0
  findings. No change to `Cargo.toml` or `Cargo.lock`.

## Review

Plan audit, Codex `gpt-6.3-astra` (high, default tier), on `be36adb3b3`: CHANGES REQUESTED, 0 P0 and 5 P1, all accepted
and closed by the build (Decisions 1 to 5). Its P2 and P3 items were taken too: the D7a test compares names, bytes and
modes through the real binary and checks no PQ marker is written; bound lines are gated before decoding; T3 seeds one
home for both implementations and compares bytes; the deviations are listed above.

Code review round 1, same reviewer, on `74e690ac5b`: CHANGES REQUESTED, 0 P0, 5 P1, 6 P2, 2 P3. All taken:

- P1: `Daemon::new` judged one read of mesh.json and served another. It now judges the loaded set's own view, and
  `run` repeats the D7a probe at the start boundary before `daemon.lock`.
- P1: the fail-closed transition raced commits and watcher registration. It now takes the mesh writer (a commit checks
  the state under it, and a refused commit closes admission before releasing it), and a watcher registers only under
  the hub lock while the node is neither failed closed nor stopping (`WatchRefused`). Tests: a transition waits for a
  commit in progress; nothing registers after it.
- P1: a failed save of a join or adopt must leave the old mesh. `Core::replace_mesh` takes effect only once saved
  (`CommitError::Unsaved`, no `saveError`); `commit_mesh` keeps Go's merge rule. Test: unwritable home, old view and
  sessions kept.
- P1: a relay start could follow a stop. Board changes and driver calls run under a link lifecycle lock, and every
  plan carries a board generation that `set_uplink` / `set_rtt` check, so a retired slot's report is ignored. Test: a
  driver paused in `start` while the node fails closed sees `stop` after `start` and no start after it.
- P1: the Windows bridge could lose the `stop` / `impl.yield` answer and broke half-close. Shutdown now waits
  (bounded) for every bridge thread still writing; the reading thread ends on the client's EOF or when the daemon
  dropped its whole end, not on a half-close; a connection over the cap gets no bridge, and a bridge thread that cannot
  start is an error. Native Windows execution is the C-2 job's (below).
- P2: the CLI's 64 KiB cap now applies to the check answer only (an `ls` over 64 KiB passes; test); the CLI probes for
  bytes queued behind the check answer as P1-C does (test with the LF on the 4096-byte read boundary: no `stop` sent);
  relay snapshot capture and publication run under the hub lock; `forgets.json`'s refused entries show as
  `unforgotten` (Go's `refusedList`, duplicates kept; test); P2-F gets a `DirectDriver` port and
  `Core::direct_request`, with P2-A's `failed` report only when none is installed.
- P3: the compact status size is checked at start; T3 now seeds an owner record and Go's own `hostkeys` record (host
  key and login user, three records) and compares a verified `status` too. Revoked members, other members and an
  account binding need P2-B's flows and are covered by G2.

Code review round 2, same reviewer, on `5978767004`: CHANGES REQUESTED, 0 P0, 2 P1, 3 P2, 2 P3; it confirmed every
round-1 fix. All taken:

- P1: a direct-listener start could follow the stop of a fail-closed transition at startup. The direct driver now
  starts and stops under the link lifecycle lock, and a start is skipped once the node failed closed or stops. Test:
  a node failed closed before `run` never starts its driver; a healthy one starts it once and stops it on shutdown.
- P1: on Windows a failed or timed-out socket write left the reading thread and an idle watcher (and its slot)
  waiting. Such a write now breaks the whole connection: both socket directions shut, the reading thread ends, the
  daemon reads EOF and the watcher returns. NOT RUN locally (no Windows target); see the Windows proof below.
- P2: `Core::stop` closes admission and watchers under the hub lock before it wakes anyone; a commit swaps its view
  into the hub while it still holds the writer (so no publication follows a fail-closed transition), which also
  replaced the commit sequence; the CLI scans only new bytes for the LF.
- P3: the queued-byte fixture sends its answer and trailing byte in one write; T3's `ask` requires complete answers,
  with the one exception (Go closing after the `continue` status) in its own helper.

Verification of the round-2 fixes, same reviewer, on `c9f1b5dfd4` (a narrow check of those findings, asked because
the lane's brief requires 0 P0 and 0 P1 from this reviewer while AGENTS.md allows two full rounds): **APPROVE**, both P1
and all three P2 resolved, no new P0 or P1; its remaining P3 (T3's lenient helper also served the Rust transcript) is
fixed: only Go's transcript may come back short.

## Open Gaps

1. The integrator line for each later lane (`daemon.install(&lane)` in `goat2-pen-cli/src/verbs/up.rs`) lands with that
   lane.
2. `ls --until-revoked` waits for P2-B's `Resolve` (`resolve.go`) and answers exit 2 until then.
3. Not ported in P2-A by design: `known_hosts` and the ssh config written on every view (`hostkeys.go`, P2-I), the
   direct listener and LAN advice (P2-F), sessions and traffic (P2-D), `pruneInvites` (P2-B), the refused-start record
   of the Windows logon task (`noteRefused`, only with a service Rust does not install).
4. The native Windows job (`windows-pen-tests`) lists `goat2-pen-cli` but not `goat2-pen-node`, so the node compiles
   there but its own tests do not run; adding it is a workflow change for the coordinator (P2-0 Open Gap 4).
