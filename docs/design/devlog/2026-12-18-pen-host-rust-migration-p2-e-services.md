# Pen host Rust migration, P2-E: services

## Goal

Lane P2-E of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2", P2-E row; "Host opt-in
switch contract": the Rust marker in the `registered` and `ready` replies and the `impl_unverified` rule; D9), on top of
[P2-A](./2026-12-18-pen-host-rust-migration-p2-a-runtime-control.md). It ports the node's services
(`service.register` and its holder, PENSVC/1 local delivery, `service.dial*`) as a `ServicesLane` that attaches through
P2-A's `Lane` / `Install`, and the `pipe`, `forward` and `service register` verbs of `goat2-pen-rust`. Class C4
(control protocol, Go-compatible wire, revoke and fail-closed enforcement). Run as a `$loop` (Plan, Audit, Build,
Check, Done) with this entry as its record.

## Baseline & Audit Evidence

Baseline: `goat2` at `ac4529f02a` (#6300, P2-A; #6299, X-1), 2026-12-18.

- Observed: `crates/goat2-pen-node/src/services/mod.rs` held only its owner comment; `pipe`, `forward` and `service`
  answered `pen: <verb> is not supported by goat2-pen-rust yet` (exit 2).
- Observed (P2-A): the server refuses every op that is not side-effect free on an unverified connection before any
  handler runs (`crates/goat2-pen-node/src/control/server.rs:164-167`), so every op this lane registers is verified
  only. `ControlConn::into_parts` moves the control slot to a holder; `take_dial_slot` takes a slot of the 512-slot
  dial pool and frees the control slot (`control/conn.rs`); `Core::admit` closes admitted handles on a view that no
  longer keeps them, on the fail-closed state and on shutdown (`runtime/hub.rs`).
- Observed (proto): Go's texts and lines already exist: `control::holder::parse_op` and the holder answer lines,
  `control::reply::{registered_line, replaced_line, DialReply}` (with the `impl` marker), `tokens::service::{service_mac,
  parse_answer, service_challenge_line, service_identity_line, member_identity_line}`, `tokens::invite::relay_origin`.
- Observed (Go): registration replaces before it replies and its dial reaches the remote node before `ready`
  (`pen/internal/daemon/services.go:526-561`, `servicedial.go:113-232`); deliveries hold a slot only for the proof
  (`services.go:270-305`); the holder queue holds 16 lines and fails terminally (`holder.go`); op lines are capped at
  4096 bytes (`clientops.go:155-172`).
- Observed: opening an outgoing session (Noise initiator over the path race, `push.go:229-273`, `race.go`) is lane
  P2-D's ("outgoing path race"), and no P2-D code exists at the baseline.

## Plan

Files (the lane's fixed scope): `crates/goat2-pen-node/src/services/**`, `crates/goat2-pen-node/tests/p2e_*.rs`,
`crates/goat2-pen-cli/src/verbs/{pipe.rs,forward.rs,service.rs}`, this entry. No manifest, lock, `lib.rs`, `runtime/**`,
`control/**` or other verb file. Every production file stays under 850 lines.

| File | Ports |
|---|---|
| `services/lane.rs` | `ServicesLane` (Lane), `Services`, `ServiceLimits` (Go's package variables), the reach reason of `reach.go` |
| `services/book.rs` | `serviceBook` / `serviceReg`: 8 names, deliveries committed per registration, the goat2 state, log rate limit, `phoneReachable`, `hasSoloBlocker`, `lookupClientByID` |
| `services/holder.rs` | `holderQueue` (16 lines, reserve/fill in order, terminal failure, `failWith`), `discardAndClose` |
| `services/register.rs` | `controlRegister`, `serveOps` |
| `services/ops.rs` | `handleOp`, `opVouch`, `opClients`, `notClientKeyLocked`, `setClients`, `opInvite`, `opCancel` |
| `services/deliver.rs` | `serveService`, `deliverTo`, `memberLine`, `readLineCap`, `logDelivery` |
| `services/dial.rs` | `controlServiceDial`, `exactMember`, `sameRelay`, `handoff`, `frameReader`, `watchAfterFin` |
| `services/opener.rs` | the `SessionOpener` port; `PathLine`, `relayLabel`, `DirectClass`, `directURLs`, `dialable`, `dialErr`, CLI `openErr` / `openServiceErr` / `onPath` |
| `verbs/service.rs` | `svcregister.go`, and the checked client connection the P2-E verbs share |
| `verbs/pipe.rs` | `pipe.go`, `pipe_orphan_*.go`, `resolve.go`, `WatchRevoked`, `sessionStopSignals` |
| `verbs/forward.rs` | `forward.go`, `netclose.go` |

## Decisions

1. **Outgoing sessions are a port, `SessionOpener`** (`services/opener.rs`). This lane needs only "race these
   candidates (direct, relays, fallback) for this payload and give me the confirmed session"; P2-D implements it, the
   integrator passes it to `ServicesLane::with_opener` and fills `pipe::session_opener` (the one wiring point both
   verbs use). Without an opener the daemon does not register the three dial ops and advertises none of their
   features, so a dial gets Go's `unknown op` (D9) instead of a dial that cannot work; `pipe` and `forward` check their
   arguments, the home, the member and the revoke watch, then exit with `opening a session to a member is not
   supported by goat2-pen-rust yet` (`forward` before it listens). The dial plan the daemon passes: `service.dial` the
   member's direct candidates and config.json's relays; `.direct` direct candidates only; `.primary` the first
   configured relay only. Go's `relayPlan` fallback relays are P2-C's and are empty here.
2. **Inbound delivery is `Services::serve_stream(core, name, remote_noise, link)`**, called by P2-D's accept dispatch
   for stream kind `service` with the session's (metered) link. It keeps Go's codes: 4429 when every delivery slot is
   taken, 4404 when nobody holds the name or the delivery fails.
3. **Every live dial stream is admitted with `Core::admit`.** Its `keep` holds while the member (by Noise key) and this
   node are both members, so a revoke of either, the fail-closed state and shutdown close it (session closed 4404, the
   program's socket closed). A registration is admitted too (`keep` always true), so the fail-closed state and
   shutdown end every holder: no holder op runs after them.
4. **The holder connection is owned by its handler.** The queue owns the writer once the `registered` answer is out;
   its end (failure, replacement, holder EOF, stop) lets the handler write the last line (`replaced`), half-close and
   discard up to 64 KiB within the drain time before the connection and its control slot drop, as Go keeps the slot
   until the drain closes. A replaced registration's deliveries are closed before anything is written to either
   holder, and `Reg::wmu` keeps its `replaced` notice behind its own `registered` answer.
5. **Frames go through a pump task** (`dial.rs`): it reads the program's frames (early bytes first) into an in-memory
   pipe the splice reads; a zero frame shuts the pipe (the program's FIN) and then any byte or end aborts; an oversized
   frame or an end mid-frame aborts. On an abort the pump never ends the pipe, so a broken program is never taken for a
   clean FIN.
6. **The CLI verbs drive only a Rust daemon.** `service register` and the revoke watch of `pipe` / `forward` open the
   control socket with the switch check (P1-C's, as `common::dial_checked`, kept whole so the holder can half-close it
   and the watch read it on a thread); a Go daemon is refused, as P2-A's `ls` and `down` refuse it.

Not ported in this lane, by scope: client and pairing admission and the closing of a dropped client's sessions and
handshakes (P2-H, `clients.go`; the book keeps the list, the invite and `lookupClientByID` for it), the push
revocation of dropped devices, an account deletion in progress (P2-G; `false`), a service invite's direct candidates
(P2-F; `[]` as Go answers without a direct listener, settable through `ServicesConfig::direct_candidates`),
`noteMemberRelay` (P2-C), the per-session traffic meter and the CLI's `traffic.report` (P2-D; best effort in Go, no
printed difference), the race trace of `GOAT2_PEN_TRACE=1` (the opener's), and Go's 30 s re-reads of a holder and of
the node's lines (`holderRecheck`, `serviceRecheck`: a Windows AF_UNIX workaround for Go's blocking reads that tokio's
reads do not need).

Wire deviations from Go, all Rust-only additions the host already tolerates (switch contract): `"impl":"rust"` in the
`registered` answer and the `ready` answer, sorted with Go's keys. `service register -h` prints `-port string` where
Go prints `-port int` (P2-A's flag parser has no integer kind and `common.rs` is not this lane's); the value is parsed
as a decimal integer with Go's `invalid value ... for flag -port: parse error` text.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/7162d7a6` | P2-E thread | services, `pipe` / `forward` / `service`, tests, this entry | see PR (2026-12-18) |

## Verification Proofs

On `goat/7162d7a6`, base `ac4529f02a` (Linux, lidge):

- `cargo test --locked -p goat2-pen-node -p goat2-pen-cli` -> exit 0: node lib 15 (P2-E: gate 3, holder queue cap and order,
  path lines, direct candidates, registration ids), `tests/p2e_register.rs` 9, `tests/p2e_deliver.rs` 7,
  `tests/p2e_dial.rs` 13, P2-A's `switch.rs` 5, `lanes.rs` 6, `failclosed.rs` 7 unchanged; CLI lib 23 (P2-E: service 7,
  pipe 5, forward 4), `checked_client` 2, `control` 3, `oracle` 1, `t3_control` 3 unchanged; 94 tests in all. The P2-E
  suites ran 30 more times under `RUST_TEST_THREADS=4` (node and CLI) with 0 failures.
- What the P2-E tests prove, all through `Daemon::install(&ServicesLane)` on scratch homes: an unverified
  `service.register` or `service.dial` gets `impl_unverified` and leaves no registration and no open; the exact
  `registered` line with `"impl":"rust"`; Go's validation texts; replacement (old holder gets
  `{"t":"replaced","id":...}` then EOF, its control slot is freed with `conn_cap` 3); the ninth name refused, a held
  name replaceable; the goat2 holder ops in order with Go's refusals (gen not rising, own key, held invite id, unknown
  op, not JSON) and a 4100-byte op line ending the registration; a holder that stops reading loses its registration
  (bounded write fails); `stop` ends holders; the queue unit tests (17th line fails it, waiters released, lines in
  reservation order, last line then half-close). PENSVC/1: both proofs and the exact identity line `J`, bytes both
  ways and both half-closes; a wrong key gets no line 3, closes 4404 and logs `proof`; a caller who is no member gets
  no line 3; no program 4404; `max_deliveries` 1 gives 4429 while a proof stalls and frees the slot at the deadline; a
  newer registration closes the old one's live delivery (4404, socket closed). Dial: no opener means no ops and no
  features, an opener adds the three features; the exact `ready` line with the marker and path; early bytes kept; a
  frame of exactly 1 MiB passes, 1 MiB + 1 aborts (4404); a byte after the FIN aborts; the FIN half-closes; with
  `conn_cap` 1 and `dial_cap` 1 a second dial is `busy` and `status` still answers while the stream runs; a revoke
  closes the live stream (4404, socket EOF) and later dials are refused before any open; refusals and a failed open
  with Go's texts; `no_direct_path` without addresses (nothing dialed) and the direct plan with them (`lan` path);
  `no_better_path` for no relay or the same origin, the primary-only plan otherwise; a hang-up during the dial drops
  the open. CLI: `service register` prints the registered line, forwards an op and exits 0 at stdin EOF, exits 3 with
  Go's text when replaced, exits 2 with Go's texts for usage, name, port, key line and no daemon; `pipe` writes the
  exact ready and path lines in one write and carries bytes (exact form), prints nothing for a named tcp pipe, exits 255
  with Go's texts for nine failures, and closes the session 4401 with Go's text when the daemon's view revokes the
  member; `Resolve` cases; `forward` opens one session per connection, prints Go's `forwarding` line, stops on stdin
  EOF when asked, exits 255 after closing open sessions 4401 on a revoke, and uses Go's exit codes for eight argument
  errors and the missing opener (nothing listens).
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings` and `cargo fmt --all --check`
  -> exit 0.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --locked | python3
  scripts/check-layers.py` -> `ok, 73 crates, 0 without a layer, 0 layer violations`.
- `pnpm check:ratchets` (`node scripts/check-ratchets.ts`) -> exit 0; `rust-file-lines-over-1000` 133 / 134, the base's
  value (no file of this diff is over 850 lines: largest `verbs/forward.rs`, 838 with the CLI test fixture); `unlocked-spawns-and-pipes`
  0 / 0 (the verb function is `pipe_cmd`, since the ratchet reads `pipe(` as an OS pipe).
- `node scripts/check-discipline.ts` -> 0 findings; `git diff --check origin/goat2...HEAD` -> clean.
- NOT RUN: Windows (the node's integration tests are `cfg(unix)`, as P2-A's; the CLI's Windows paths compile only
  through the C-2 job's cross-lint, not run here); the Go oracle differential for `pipe` / `forward` / `service`
  (G2, needs P2-D's opener and a relay).

## Review

Code review round 1, Codex `gpt-6.3-astra` (high, default tier), on `5f21c785a9`: CHANGES REQUESTED, 0 P0, 5 P1, 5 P2.
All taken:

- P1: a revoked or failed-closed dial stream could still deliver bytes (the splice was polled before a ready abort)
  and closed 4404. The stream now ends through a `biased` select that checks the abort first at every poll, the
  gate's callback closes the session itself with the reason's code (4401 for a revoke or the fail-closed state, 4404
  on shutdown; Go closes 4401 before it aborts, `daemon.go:1315-1319`), and the frame pump ends with the stream
  (`AbortOnDrop`). Test: 40 live streams, revoke, every member then sends DATA; every program reads EOF with zero
  bytes and the session closes 4401. On the old code the same test failed (4404 instead of 4401, and with the code
  check removed, leaked bytes in 1 of 3 runs).
- P1: a dial whose open was pending sat outside admission, so the fail-closed state did not cancel it. The stream is
  now admitted before the open and the open races the gate (abort first). Test: fail-closed while the fake opener
  holds the open: the open is dropped, the program gets `refused` with `this node failed closed: ...`, the dial slot
  is free again.
- P1: a registration's end cancelled its deliveries only asynchronously, and line 3 ignored the abort. The gate's
  callback of a registration now ends it in the book and aborts its deliveries synchronously (as the book's add does
  for a replacement), the delivery checks the abort before line 3 and races its write against it, the splice checks
  it first at every poll, and a `Committed` guard uncommits however the delivery future ends. Tests: 40 live
  deliveries, a newer registration, then DATA from every member: every retired program reads EOF with nothing; the
  fail-closed state ends the registration and closes a live delivery with nothing after it. (The delivery tests pass
  on the old code too, by timing; the fix is by construction.)
- P1: `pipe` / `forward` took an `{"error"}` or invalid first watch line as a served watch. Go's `Next` makes both an
  error (`control.go:950-964`), so they are now `ErrWatchDropped` and nothing opens; a later error line ends the watch.
  Test: a failed-closed daemon answers `watch` with its error; `pipe` exits 255 with Go's text and the opener is never
  called.
- P1: production stdout went through tokio's `Stdout`, whose std line buffer held a small binary answer until the FIN.
  `pipe` now writes through its own descriptor (a `tokio::fs::File` over fd 1 or the stdout handle, unbuffered as
  Go's `os.Stdout`) and closes it at the FIN. Test: three bytes are readable from a socket pair before the shutdown, and
  the shutdown gives EOF.
- P2, taken: `service register` dies with the daemon's `{"error"}` text (Go's `Next`; test with a failed-closed
  daemon); the end grace with every op answered is a release (exit 0, Go checks it first); `forward` reaps finished
  connection tasks; the holder's client-key check reads the view right before the swap (round 2 then moved it under P2-A's hub lock);
  `pipe` exits
  255 silently, closing the session, when its ready line cannot be written.

Code review round 2, same reviewer, on `80db9a7b11`: CHANGES REQUESTED, 0 P0, 2 P1, 2 P2, 1 P3; it confirmed every
round-1 fix with its original probes. All taken:

- P1 (dial and delivery): a `biased` select cannot interrupt a splice poll that is already running, and the session's
  close was only scheduled, so a transition that returned while a splice poll was paused before its read could still
  pass bytes. Each stream now has one `Gate` (`services/gate.rs`): its close is synchronous and final, the writer to the
  program (`Gated`) holds the gate's read lock through each single write poll and refuses once it is closed (so a
  close waits for a write in progress and none follows it), the link to the member (`GatedLink`) refuses sends, and
  the close tells the session to close inside the transition (`close_link_now`: at once when the link closes
  synchronously, else spawned), as Go's `sec.Close` runs before the abort. Line 3 of a delivery is written through the
  same gate. Tests, the reviewer's repro as a regression: a link whose `recv`, once woken, waits inside its poll before
  reading and whose `close` completes only on a later poll; while it waits, a revoke (dial) or a newer registration
  (delivery) returns, the member then sends DATA, the poll is released: the program reads nothing and the dial's
  session closes 4401. Both tests fail on `80db9a7b11` (3 of 3 runs for the dial) and pass now.
- P2: the watch line is now decoded with Go's `WatchLine` types (`t`, `at` as int64, `members` / `revoked` lists of
  `{nodeId, name}` strings, null allowed, unknown members ignored), so a `revoked` object, a numeric `nodeId` or a
  fractional `at` is a dropped watch, as Go's `json.Unmarshal` refuses them (test). The holder's client-key check now
  reads the view under P2-A's hub lock and keeps it through the swap (lock order hub, then book), so no view admitting
  one of the keys as a member is published between the check and the swap.
- P3: the stdout regression test no longer flushes before it reads.

Verification of the round-2 fixes, same reviewer, on `ca370ac2c7` (a narrow check of those findings, as P2-A did):
every round-2 finding resolved, and 3 new P1 in the new gate itself, all taken:

- P1: `close_link_now` polled the close on the caller's thread, which may be a plain thread (P2-A's fail-closed
  transition can run on one); a link whose close spawns then panicked and aborted the sweep. The first poll now runs
  inside the captured runtime (`Handle::enter`).
- P1: the same helper dropped a pending close and started another, and a link that marks itself closed before its close
  frame is written (P1-D's mux uplink) ignores the second one, so no close frame went out. It now keeps one owned close
  future, polls it once and spawns that same future when it is not done.
- P1: `GatedLink` checked the gate only when the send future was built, so a send built before the close could still
  deliver after it. The gate's read lock is now held through every poll of the send, its first included.
- Tests (`services/gate.rs`): a close from a plain thread on a link whose close spawns and finishes its frame only on a
  later poll writes exactly one close frame; a send built before the close sends nothing after it. Both fail on
  `ca370ac2c7` and pass now.

Verification of the gate fixes, same reviewer, on `6c5e9bea2a`: **APPROVE**, 0 P0 and 0 P1. All three gate P1s
resolved: four live dials failed closed from a plain thread all closed 4401 with zero late bytes, a mux-like contended
writer emitted exactly one close frame (also with an explicit retry), and a send built or pending at the gate's close
wrote nothing; no new P0 or P1.

To keep every production file under 850 lines, the CLI tests' fixture moved to `verbs/forward.rs` and two `pipe` tests to
`verbs/service.rs` (`split_flags` and `ClosingStdout` became `pub(super)` for them).

## Open Gaps

1. Integration (P2-A integrator, with P2-D): `daemon.install(&ServicesLane::with_opener(..))` in
   `goat2-pen-cli/src/verbs/up.rs`, P2-D's accept dispatch calling `Services::serve_stream`, and `pipe::session_opener`
   returning P2-D's opener. Until then the shipped binary's daemon does not serve `service.register`, and `pipe` /
   `forward` stop at the missing opener.
2. P2-H reads the goat2 registration's client list and invite (`Services::client_by_id`, the book's invite) and owns
   closing a dropped client's sessions before the `clients` answer; P2-G supplies "account deletion in progress"; P2-F
   supplies the invite's direct candidates; P2-C supplies fallback relays for `service.dial` and `noteMemberRelay`.
3. G2's ports of `services_test.go`, `servicedial_test.go` and the raw holder client of `clientops_test.go` against Go,
   and the `pipe @service` / `forward` differential, need P2-D.
