# Pen host Rust migration, P2-C: relay links

## Goal

Lane P2-C of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2", P2-C row; D9), on top
of [P2-A](./2026-12-18-pen-host-rust-migration-p2-a-runtime-control.md) (`Lane` / `Install`, `LinkDriver`, the relay
board, the zero-relay gate). It gives the Rust node real relay uplinks: one uplink slot per relay over
`goat2-pen-net`'s `Uplink`, relay recovery (learned and fallback relays), the wake check, renewal of every uplink
after an entitlement change, 4409 handling, op `relays`, and the `relay add`, `rm`, `ls` and `download` verbs.
Class C4 (control op, persisted relay state, network behaviour shared with the Go node).

## Baseline & Audit Evidence

Baseline: `goat2` at `ac4529f02a` (#6300, P2-A), 2026-12-18.

- Observed: `crates/goat2-pen-node/src/links/mod.rs` holds only the owner doc; `goat2-pen-cli`'s `relay` verb answers
  `pen: relay is not supported by goat2-pen-rust yet` (exit 2).
- Observed (P2-A): with the zero-relay gate open, configured relays and no `LinkDriver`, `Daemon::run` refuses the start
  (`runtime/reach.rs` `uplinks_unsupported`). `start_uplinks` opens one board slot per configured relay as
  `connecting` and calls `LinkDriver::start` under the link lifecycle lock with the board generation; `stop_uplinks`,
  the gate's hold and the fail-closed transition call `LinkDriver::stop` under the same lock. The reach loop
  (`reach_loop`, `meant_to_be_reached`, the saved invite book) is P2-A's already; P2-C plugs into it.
- Observed (Go): one slot per relay with its own `Uplink` sharing one accept queue; 4409 is `replaced` and dials again
  after 10 s doubling to 60 s; not-live-member is `parked`; `up` rewrites `daemon.json`
  (`pen/internal/daemon/daemon.go:754-1125`). Wake: every 5 s, a wall clock that ran more than 10 s ahead of the awake
  clock redials every uplink (`wake.go`). Recovery: with this build's relay list and a configured relay on it, three
  checks over 30 s with no configured or learned uplink up open fallback uplinks on the list's other relays; a member
  answering on one makes it learned (`relays-learned.json`, under the configured list it was learned with); an explicit
  relay change forgets them (`relayrecovery.go`). Renewal: one relay at a time, in band when the relay offers
  `cap:1:auth-refresh`, else make-before-break with a fresh uplink the relay takes by its first pong or the 4409 it
  sends the old one; a 4409 within 30 s of a given-up renewal redials at once (`uplink_renew.go`).
- Observed (Go CLI): `relay add|rm <url>` edits the list offline under the state lock, or sends op `relays` to the
  daemon (`setRelays`, `shared.go:163-190`); `relay ls` prints the daemon's relay states or `daemon not running`;
  `relay download [url]` prints or sets `downloadRelay` (`relaycmd.go:37-187,762-830`).
- Coordinator decision (2026-12-18, origin thread): op `relays` is P2-C's (the D9 table listed it under P2-B); P2-B's
  `reconnect` calls a public links helper.

## Plan

Files (lane scope only): `crates/goat2-pen-node/src/links/**`, `crates/goat2-pen-node/tests/p2c_*.rs`,
`crates/goat2-pen-cli/src/verbs/relay/**` (`serve` and `check` stay unsupported for P3-0), this devlog. No manifest,
lock, `lib.rs`, `runtime/`, `control/`, `up.rs`, `common.rs` or Go change. Every file stays under 850 lines.

### Node (`links/`)

- `mod.rs`: `LinksLane` (implements `Lane`) holding `Arc<Links>`. `install` loads the identity from the home, installs
  the `LinkDriver`, registers op `relays`, and one task that runs the wake and recovery loops and, on stop, waits for
  every uplink task to end (drained within P2-A's bound). `LinkOptions`: this build's relay list for recovery
  (`None` = off, `GOAT2_PEN_RELAY_RECOVERY=off`), the fallback delay (30 s), the 4409 backoff (10 s / 60 s), the renewal
  gap and timeout (3 s / 20 s), the net environment of the uplinks, the clock of the wake and recovery loops (sleeps,
  awake reading, wall reading; tests pass `ManualClock`), the entitlement source (P2-G; none gives no token).
- `slots.rs`: the driver. Its own `Mutex<State>` (slots, board generation, fallback on, renewals, learned relays,
  abandoned renewals, run token) is taken after P2-A's link lifecycle lock and before the board and hub, never the other
  way. Each slot owns an `Uplink` on the shared `AcceptQueue` and a `Cancel` child of the run token; its callbacks
  set the slot's state and report it to the board with the generation of the current slot list (a retired or not yet
  swapped slot reports nothing): `up`, `connecting`, `replaced` (4409), `parked` (not-live-member), round trips.
  A change of the slot list (learned, fallback on or off) reopens the board with every slot's current state under the
  lifecycle lock. `stop` cancels every slot and renewal and turns fallback off. `daemon.json` is rewritten on up and
  4409 while the node runs.
- `plan.rs`: `relayPlan` (configured, learned, fallback by origin), `onList`, `relays-learned.json` (load at
  install, forgotten when learned under another configured list, last 8 kept), `CleanRelays`, `ValidRelays`,
  `DownloadRelayOf`, `downloadOrigin`.
- `recovery.rs`: the recovery loop (three checks over the fallback delay), `setFallback`, `noteMemberRelay` (public,
  for P2-D's sessions), `forgetLearnedRelays`.
- `wake.rs`: the wake loop (5 s, a jump over 10 s redials every uplink, counts the wake on a `watch` channel other
  lanes subscribe to for the entitlement refresh, relay winners and addresses).
- `renew.rs`: `renewUplinks` (public, for P2-G), in-band renewal, `renewSlot` make-before-break, abandoned renewals.
- `ops.rs`: op `relays` (`setRelays`: clean, validate, save, forget learned, restart the uplinks, answer `status`) and
  the public `reload_relays` P2-B's `reconnect` calls.

### CLI (`verbs/relay/`)

`mod.rs` dispatch with Go's usage and unknown-command texts; `edit.rs` (`add`, `rm`: offline under the state lock with
`relaysOff` on an empty list, or op `relays` on a checked connection to a Rust daemon); `ls.rs`; `download.rs`.

### Tests (proof)

- Unit: plan and on-list rules, learned file round trip and its configured-list rule, wake jump arithmetic, recovery
  counting, clean/valid relays, download origin, CLI texts on scratch homes (offline and with an in-process daemon).
- `tests/p2c_links.rs` (live, Go `relay serve --plain` built from this checkout, every child waited for before any
  deadline): `Daemon::install(&LinksLane)` brings the uplink `up` in `status` and the snapshot; the reach gate holds
  a solo node `anonymous` and opens and closes with a reach policy; a second uplink with the node's identity makes the
  relay end the node's uplink 4409 (`replaced`) and the node takes it back; op `relays` adds and removes relays
  (uplink up on the new one, `config.json` saved, bad lists refused with Go's text); a wake jump on the manual clock
  redials every uplink and a tick without one does not; recovery opens a fallback uplink after three failed checks and
  learns it, closes the other fallbacks, and a restart reopens the learned relay; renewal moves the uplink to a fresh
  socket without leaving `up`; stop and the fail-closed state end every uplink task.

Gates: `cargo test --locked -p goat2-pen-node -p goat2-pen-cli`; `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli
--all-targets -- -D warnings`; `cargo fmt --all --check`; `python3 scripts/check-layers.py` (both modes);
`pnpm check:ratchets` (`rust-file-lines-over-1000` stays 132/134); `node scripts/check-discipline.ts`; `git diff --check`.

## Decisions

The plan audit (below) asked for four P1 changes; the build makes each:

1. **Relay changes commit under the D7a writer.** Op `relays`, `reload_relays` (P2-B's `reconnect`) and a learner
   take the links' relay-change lock, then P2-A's mesh writer, and refuse (`this node failed closed: <reason>`, or
   `the pen daemon is stopping`) once the node failed closed or stops, before config.json or `relays-learned.json` is
   written (`links/recovery.rs` `commit_guard`). The guards are released before `Core::start_uplinks`, which takes the
   lifecycle lock itself. Test: a relay change after the fail-closed transition is refused and config.json is unchanged.
2. **Every task is owned.** Uplink and renewal tasks are spawned through the links' tracker; `LinkDriver::stop` (shutdown,
   the gate's hold, the fail-closed transition) cancels every slot and renewal at once, the lane task waits for all of
   them on shutdown, and dropping the lane task (P2-A ends lane tasks past its drain bound) aborts them. `daemon.json`
   is rewritten under the slot state lock and only while uplinks run, so nothing writes it after the stop. Tests: the
   daemon's stop leaves no task and no `daemon.json`; the fail-closed state ends every uplink task while the daemon runs.
3. **Renewal is Go's handover.** A slot tracks its socket (`connected`) apart from its published state; while a renewal
   runs, the old socket's drop and log lines are held back; the fresh slot keeps its state privately and reports nothing
   until swapped in; the relay takes it by its first pong or the old socket's 4409; a superseding renewal waits for the
   previous one and never cuts a waiting fresh uplink short; token digests skip slots already on the token; in-band
   renewal is bounded to 10 s as a whole; a given-up renewal makes the next 4409 on that relay within 30 s redial at
   once. Tests: in-band renewal on a Go relay that checks entitlements (no new socket); an in-band refusal followed by a
   make-before-break renewal on a new socket with every `watch.snapshot` frame still `up`.
4. **Recovery stays on the channel's list.** `LinkOptions::new(channel, recovery)` uses that channel's compiled list
   (`GOAT2_PEN_RELAY_RECOVERY` turns it off); the plan is recomputed from config.json, the learned list and the
   channel list on every use, so a tampered or stale learned entry is never dialed; eligibility is checked again under
   the relay-change lock. `Links::relay_plan` and `Links::note_member_relay` are public for P2-D's inbound and outgoing
   sessions, and `Links::set_relays` for P2-B's mesh replacement. Tests: fallback, learning, closing, restart; a file of
   another configured list, an off-list entry, a private-relay home.

P2 items taken: a changed list and a changed `relaysOff` marker are told apart; `reconnect` keeps the held config when
the file is absent and restarts unchanged lists when an uplink is `replaced`; config saves keep a `downloadRelay`
written meanwhile; op `relays` answers `base_status` (Go's `d.status()`); `Links::ups` counts every current uplink
coming up (P2-B's `pushAll`), `daemon.json` is rewritten on down too, `relay_reached_up` / `relay_last_up_ms` keep
the LAN advice latches (P2-F), `Entitlement::rejected` carries auth refusals (P2-G); the wake test waits for the timer
to register, moves the wall and awake readings apart, acknowledges every tick and counts authentications per relay
(no wake at exactly 10 s, one redial at 60 s, none on the next tick); CLI tests cover usage, no-op and refused edits
(file bytes unchanged), unsafe installer origins, the Dev default and a Go daemon refused with nothing changed.

Deviation from Go: `relay ls` with a daemon that fails the implementation check exits 1 (as goat2-pen-rust's `ls`
does) where Go's `relay ls` would fall back to config.json.

Integration (P2-A integrator, outside this lane's files): `crates/goat2-pen-cli/src/verbs/up.rs` adds
`daemon.install(&LinksLane::new(LinkOptions::new(channel, env_bool(true, &[env("RELAY_RECOVERY")]))))`, and
`crates/goat2-pen-cli/tests/t3_control.rs`'s case that expects a start needing uplinks to be refused changes with it.
P2-D consumes `Links::accept_queue`; P2-G calls `Links::renew_uplinks` and sets `LinkOptions::entitlement`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/c6021f6e` | P2-C thread | `links/`, `relay` verbs, `tests/p2c_*.rs`, this entry | see PR (2026-12-18) |

## Verification Proofs

On `goat/c6021f6e`, base `ac4529f02a` (macOS, Go 1.27.4 oracle built from this checkout):

- `cargo test --locked -p goat2-pen-node -p goat2-pen-cli` -> exit 0 on the final head: node lib 20 (`links` unit tests
  15 with 5 lifecycle tests), `tests/p2c_links.rs` 8, `tests/p2c_recovery.rs` 2, P2-A's `switch` 5, `lanes` 6,
  `failclosed` 7 unchanged; CLI lib 11 (4 `relay` tests), `oracle`, `t3_control`, `control`, `checked_client`
  unchanged and green. The live tests run Go `relay serve --plain` children (one with `--require-entitlement` and a test
  key) in scratch homes, each waited for by its listening line before any deadline.
- Ten repeated runs of `p2c_links`, `p2c_recovery` and the node lib on `6bfd4542c1` and five of the lifecycle tests
  on the final head: no failure. NOT RUN: a 50-run proof under CPU load (no test here bounds a fake child with a short
  deadline; the AGENTS.md load-proof rule targets those, and this machine is not an idle lane machine).
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings`, `cargo fmt --all --check`,
  `git diff --check origin/goat2...HEAD` -> clean.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata ... | python3 scripts/check-layers.py` -> `ok, 73
  crates, 0 without a layer, 0 layer violations`. `pnpm check:ratchets` -> exit 0, `rust-file-lines-over-1000` 133 /
  134: the base `ac4529f02a` counts 133 already (P2-A recorded 132 on its own base) and this change adds no file over
  1000 lines (largest new production file `links/slots.rs`, 755 lines). `node scripts/check-discipline.ts` -> 0
  findings. No change to `Cargo.toml` or `Cargo.lock`.
- NOT RUN: Windows (cross-lint and the native Pen job). The new code has no `cfg(windows)` path, and the node's live
  and lifecycle tests are `cfg(unix)` like P2-A's (P2-A Open Gap 4).

## Review

Plan audit, Codex `gpt-6.3-astra` (high, default tier), on `cc95823ba2`: CHANGES REQUESTED, 0 P0, 4 P1, 5 P2, 1 P3; all
taken (Decisions above).

Code review round 1, same reviewer, on `a2ffa69117`: CHANGES REQUESTED, 0 P0, 5 P1, 6 P2, 2 P3. All taken:

- P1: the drain took the task handles out of the tracker, so a dropped lane task detached them. The tracker now keeps
  an abort handle per task and a live count until each task ends (a guard in the task); the drain closes the tracker
  (nothing registers after it), waits for the count to reach 0, and aborts every handle left when it is dropped. Test:
  a drain aborted while a task is pending leaves no task running; a drain returns once the last task ended.
- P1: renewal settlement and slot callbacks did not share a lock. A slot's state change and its publication, the
  renewal's takeover marks (4409, first pong) and the whole settlement (taken rechecked, source copied from the old
  slot's current one, swap, the fresh slot's state and round trip published) now run under the slot state lock.
- P1: new dials during the D7a transition. Every dial and redial (new slot, fallback, learner, renewal, wake redial,
  board reopen) is admitted under P2-A's lifecycle lock only while the node is neither failed closed nor stopping.
  Test: after `close_admission` (P2-A's first step) and before the driver stops, fallback, learning, redial and a
  relay change start nothing; the same fallback on an admitting node starts one uplink.
- P1: a failed save changed the held config. The change is staged: config.json is written first, then the held config
  and the learned relays change. Test: a save into a read-only home fails with nothing changed, the same change
  retried saves and starts the uplink.
- P1: `state.lock` was awaited under the mesh writer. It is now tried without waiting; while another holder has it,
  every guard is released and the change retried every 50 ms until it succeeds, the node fails closed or stops. Test:
  with `state.lock` held, the fail-closed transition completes and the pending change ends with its refusal.
- P2: `reload_relays` reads config.json under the relay-change lock; install refuses an identity that differs from the
  daemon's; a learner promoting a slot during a renewal keeps its source through the swap; `relay add|rm` refuses an
  answer that is not a JSON object (Go's `Client.Next`); the renewal tests prove the `watch.snapshot` stream with a
  barrier frame (distinct LAN advice) and every earlier frame naming the relay `up`, and check the reader parsed every
  frame; the live tests wait for the producers they assert on (`ups`, `daemon.json`, the renewal log, the first pong
  before the competing uplink); the wake test runs two relays and checks both after the last normal tick; manual
  clock waits are bounded.
- P3: `download_origin` uses Go's `ParseIP` and loopback rules (`[::ffff:127.0.0.1]` is loopback, a zone is not an
  address); the devlog's trailing blank line is gone.

Not taken as a separate test: a deterministic interleaving of a renewal's settlement with a callback (no hook exists in
`goat2-pen-net`'s uplink to pause one); the serialization is structural (one lock) and both renewal paths run live.

Code review round 2, same reviewer, on `6bfd4542c1`: CHANGES REQUESTED, 0 P0, 1 P1; it confirmed the tracker, the
callback/settlement lock, the staged save and the non-blocking `state.lock` retry, and found no new lock cycle or std
guard held across an `.await`. The P1: an uplink already in backoff dials again by itself inside its task, so between
P2-A's D7a mark and the driver's stop a second dial could start (task counts stayed the same). Every uplink task now
checks the D7a mark before each poll of the uplink and, once marked, drops the uplink instead of polling it (no lock
held). Test `an_uplink_in_backoff_never_dials_again_once_the_node_is_marked_failed_closed`: a listener that drops
every connection counts TCP connects; the uplink's backoff runs on a manual clock with fixed jitter; after
`close_admission` and a clock step past the backoff the task ends with one connect. It failed on `6bfd4542c1` (the
task kept dialing; timeout) and passes with the fix.

Verification of the round-2 fix, same reviewer, on `1a8d2c581a` (a narrow check, asked because the lane's brief
requires 0 P0 and 0 P1 from this reviewer while AGENTS.md allows two full rounds): **APPROVE**, the P1 resolved (the
mark is checked before every poll of the uplink, so ordinary and 4409 retries are covered; `Core::fail_closed` returns
an owned value, so no hub guard is held while the uplink is polled or dropped), no new P0 or P1. Its test note is taken:
the regression runs on a current-thread runtime, so the uplink is parked on its backoff before the clock moves.

## Open Gaps

1. Integration (P2-A integrator): the `daemon.install(&LinksLane::new(...))` line in `goat2-pen-cli`'s `up`, and the
   `t3_control` case that expects a start needing uplinks to be refused. Until then `up` refuses such a start as P2-A
   left it.
2. Sessions (P2-D): nothing answers the relay sessions on `Links::accept_queue` yet (the uplink closes sessions past its
   queue of 512), and `note_member_relay` is called by nobody yet, so learning happens only through the API.
3. Not ported here by design: the entitlement refresh loop and `pokeEntitlementRefresh` (P2-G; D7a refuses every
   entitlement, so a node presents none), `forgetRelayWinners` (P2-D), `kickAddrs` on wake (P2-F), `pushAll` on up
   (P2-B, from `Links::ups`), `deletionHolds` (P2-G), `relay serve` and `relay check` (P3-0).
4. A renewal settling against a socket callback has no interleaving test (no pause hook in `goat2-pen-net`'s uplink);
   the two share one lock and both renewal paths run live.
