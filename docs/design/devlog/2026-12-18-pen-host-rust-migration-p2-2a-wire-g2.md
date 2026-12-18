# Pen host Rust migration, P2-2a: the wired node and Gate G2

## Goal

Lane `P2-2a-wire` of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2", "Gate G2 (MVP,
two hosts, Go and Rust mixed)"), on top of P2-A to P2-F
([A](./2026-12-18-pen-host-rust-migration-p2-a-runtime-control.md),
[B](./2026-12-18-pen-host-rust-migration-p2-b-membership.md), [C](./2026-12-18-pen-host-rust-migration-p2-c-links.md),
[D](./2026-12-18-pen-host-rust-migration-p2-d-sessions.md), [E](./2026-12-18-pen-host-rust-migration-p2-e-services.md),
[F](./2026-12-18-pen-host-rust-migration-p2-f-discovery.md)). `goat2-pen-rust up --foreground` runs a node with every
lane built so far, their ports connected, and Gate G2 proves it in live Go and Rust mixed meshes. Class C4 (session
admission, control protocol, persisted mesh state, network behaviour shared with Go).

## Baseline & Audit Evidence

Baseline: `goat2` at `bc2c9baf40` (#6306, P2-F; A #6300, B #6303, C #6301, D #6304, E #6305 below it), 2026-12-18.

- Observed: `crates/goat2-pen-cli/src/verbs/up.rs` installed no lane; a start needing uplinks was refused
  (`goat2-pen-rust cannot open relay uplinks yet`), `pipe` and `forward` stopped at `session_opener` returning
  none, and nothing answered a session.
- Integration seams the lanes left (each devlog's Open Gaps): P2-B `MemberDialer`, `RelayHooks`, `serve_mesh`,
  `join_psk`, `serve_join`; P2-C `Links::accept_queue`, `note_member_relay`, `relay_plan`; P2-D desks, signals,
  `Sessions::open_member`, `TrafficBook::report`; P2-E `ServicesLane::with_opener`, `Services::serve_stream`,
  `pipe::session_opener`; P2-F `DiscoveryLane::with_accept`, `forget_relay_winner`.
- Observed: P2-C and P2-D each built their own accept queue; nothing served `traffic.report` (P2-B and P2-D each left
  it to the other); P2-D's initiator opened kind 0x01 only, so a token join had no initiator.

## Plan and Decisions

The integration lives in one new module, `crates/goat2-pen-node/src/wiring/` (`mod.rs`, `dial.rs`, `desks.rs`), and
`up` installs it with one call. Small seams were added in the lanes where a port was missing; every change outside
`wiring/` is listed here.

1. **One accept queue** (Go's `d.accept`): the sessions lane owns it; `LinksLane::with_accept` (new) and
   `DiscoveryLane::with_accept` hand it to the uplinks and the direct listener.
2. **Outgoing sessions.** `MemberDialer::open_mesh` races the member's direct candidates (signed addrs, then mDNS,
   `direct_urls_for_member`), the relay plan's mesh relays and its fallback (`push.go:164`). `open_join` is Go's
   `Join` session: `OpenAny` over the token's relays (control sessions, a relay that fails other than 4401/4400 is
   dropped and the rest race again) with the kind 0x03 initiator and the invite PSK, retrying 4404 after 300 ms, 1 s
   and 2 s (`push.go:189-301`); `Initiator::start_kind` (new, `sessions/race.rs`) takes the kind and PSK.
   `service.dial` gets a `SessionOpener` over the same race, held at the gate, noting the winning relay; with a new
   `ServicesConfig::relay_plan` its every-path mode races the relay plan and its fallback as Go's `servicedial.go:177`
   (it raced config.json's relays only before). The CLI's `pipe` and `forward` get `wiring::cli_opener`: the same
   initiator and race from the CLI process with the node's identity and the process PQ policy (`GOAT2_PEN_PQ`, then
   `--require-pq`), as Go's CLI dials.
3. **Pushes are held on the peer only.** `Sessions::open_member_push` (new) holds a push at the gate while the member
   is one, not while this node is one: a `leave` pushes after signing its own revoke, and the old hold refused that
   dial 4401, which `leave` counts as taken, so a Rust leave never reached a Go member (found by G2; Go's push sessions
   are never registered, `push.go:164-174`). The fail-closed state and the shutdown still end a push.
4. **Desks and signals.** `mesh` streams go to `serve_mesh` with the session's deferred flag; `join` is admitted
   with `join_psk` and served by `serve_join`; a member's `service` stream goes to `serve_stream` over the session
   metered into the traffic window (`meterAccepted`). Signals: `joining_out` from membership, `member_session_on` to
   `note_member_relay`.
5. **Relay knowledge.** `RelayHooks` reads the relay plan; `Links::forget_learned` and `Links::any_replaced` (new,
   `links/recovery.rs`) take the relay-change lock and the mesh writer as P2-C's other relay changes do. The traffic
   window counts the learned and fallback relays by name (`trafficPaths`). Op `traffic.report` is served over the
   window (`{"t":"counted"}` or Go's error texts).
6. **Pushes Go starts outside membership's ops**: on every uplink that comes up (`onUplink`) and after this node
   signed a new addrs record (`checkAddrs`); running pushes end with the daemon.
7. **Close frames before a solo halt.** A revoke that leaves the node alone also closes its zero-relay gate. P2-D's cut
   sends the session's close frame from a task, so the reach loop could halt the uplink first and the relay then ended
   the revoked peer's session 4404 ("refused port") instead of 4401 ("did not admit this node"): 2 of 36 revokes under
   load in Rust, 0 of 36 in Go. Each gate close now holds a `runtime::closes::WireCloseGuard` until its frame is written
   (`Cut::cut_counted`), and the reach loop waits (at most 1 s) for none to be left before it halts the uplinks, the
   order Go's `viewChanged` gives (`daemon.go:1300-1361`). After the fix 0 of 72 (and the G2 regression below).
8. **CI.** `goat2-pen-node` joins `WINDOWS_PEN_CRATES` in `Windows Pen tests`: its lib tests run natively there; its
   daemon integration tests and every G2 test are `#[cfg(unix)]` and compile out.
9. **T3.** `t3_control`'s start that needs uplinks now runs: Go and Rust both report a relay nobody serves as
   `connecting`. `status` compares with `features` removed from both and checks that Rust's list is an ordered part
   of Go's; the first `watch.snapshot` frame masks `gen` (a positive count of publications; Rust's lanes publish their
   first state separately).

10. **A token join is held at the gate** (review round 1, P1). `Dialer::open_join` registers with `Core::admit` before
   its first dial; the gate's close (fail-closed, stop) fires a cancel that ends the relay race, the handshake (its
   confirmation included) and the 4404 retry waits at once, and closes a claimed link (Go's `ctx`, `push.go:213,
   292-296`). Membership holds the returned link itself (`membership/join.rs:421-435`), whose admission is refused
   once the node failed closed.
11. **One close per session, counted from the view change** (round 1, P2). Every closer of a session awaits the same
   close (`Cut::close_conn`, a shared once-cell), so a close that lost the race returns only once the frame is out, and
   the first cut's code is the one sent; the view change that dooms sessions takes a `WireCloseGuard` under the hub
   lock, before the view is visible, held until each doomed session's own close is counted.
12. **Round 1 P2/P3 taken:** the addrs push subscribes at install and restarts its counter in a new mesh; membership's
   dialer holds the shared state weakly (no ownership cycle; `tests/wiring_lifecycle.rs`); `service.dial`'s sessions
   are metered into the traffic window under the path that won (`servicedial.go:238-242`); the CLI opener keeps one
   relay-winner cache for the process (`pathrace.go:126-159`).

Not wired, by scope: the `addrs` desk and client admission (P2-H), account and code joins (P2-G), `ls --until-revoked`
(P2-A Open Gap 2), the service invite's direct candidates (`ServicesConfig::direct_candidates`, P2-H), entitlements.

## Gate G2

Harness `crates/goat2-pen-cli/tests/g2_support/` (`mod.rs`, `programs.rs`): Go `relay serve --plain` children
(killable and restartable on their port), Go or Rust daemons on scratch homes in `/tmp` started with a ready pipe and
a cleared environment, verified control ops, a PENSVC/1 echo program, `service register` holders, `pipe` and
`forward` children, TCP echoes, a stranger session from the node crate's own initiator. Every child proves it started
before a deadline is armed; children are killed and reaped on drop; a failing test prints daemon and relay logs.

Topology matrix: each scenario runs Go-Go, Go-Rust, Rust-Go and Rust-Rust at once, and each topology's transcript
(ids, keys, mesh id, URLs and ports masked) must equal Go-Go's.

| Scenario | Test | Go-Go | Go-Rust | Rust-Go | Rust-Rust |
|---|---|---|---|---|---|
| invite and join, `ls --json` converges, `name`/`owner` sync both ways, restart from saved homes | `g2_mesh::g2_join_sync_and_restart_in_every_topology` | pass | pass | pass | pass |
| a service on each side via `pipe @service` (ready, path, identity lines) and `forward` (forwarding line) | `g2_mesh::g2_services_reached_with_pipe_and_forward_in_every_topology` | pass | pass | pass | pass |
| revoke closes a live stream (4401 text), propagates; `leave` | `g2_mesh::g2_revoke_closes_live_streams_and_leave_in_every_topology` | pass | pass | pass | pass |
| uplink failover between two relays and back | `g2_paths::g2_uplink_failover_between_two_relays_and_back_in_every_topology` | pass | pass | pass | pass |
| direct LAN path over the relay once enabled | `g2_paths::g2_direct_lan_path_chosen_over_the_relay_in_every_topology` | pass | pass | pass | pass |
| saved `pq-require` refuses a classical session | `g2_paths::g2_a_home_requiring_pq_refuses_a_classical_session_in_every_topology` | pass | pass | pass | pass |

D7a (`g2_d7a.rs`, Rust node with Go and Rust peers; four tests): a joined home with `entitlement.token`, `delete_intent.json`,
`account-signed-out` or an account `account_state.json` is refused (exit 1 naming the file, home unchanged, no socket),
then serves again without it; five bound-invite request shapes and `invite.cancel`/`status`/`ack` answer Go's
`unknown op` with no offers.json and mesh.json unchanged, and a plain invite still admits; a Go member's batch carrying
an account binding and a revocation, pushed while a Go CLI holds a live direct session to the Rust node, fails it
closed (the Go member's push is not taken: it reads 4404 or 4507, depending on which of its two pushes, the one when its
uplink comes up or the `push` op, carried the batch, or 1006 when the same transition's stop of the direct listener
drops the socket before the session's close frame), the live session ends, mesh.json is byte-identical (nothing committed), every uplink is
`fail-closed` (the configured relay listed, halted), `name`, `push`, `invite`, `revoke`, `direct.set` and `service.dial` answer `this node failed closed:
<reason>`, `ls` exits 1 with it, a new direct session is not delivered, and `down` still stops it; a Rust node whose join is in its 4404 retries when
it fails closed ends the join at once and dials nothing more (fails without decision 10: the join runs its retries to
the inviter's 4404).

Ported Go scenarios (process level, Rust node under test, Go peer, mirror where cheap):

| Go test | Rust test |
|---|---|
| `daemon_test.go:206`, `:227`, `:268`, `:285`, `:308`, `:356`, `:623`, `:703`, `:735` | `g2_daemon.rs` (table in its header) |
| `services_test.go:210`, `:254`, `:297`, `:445`, `:461`, `:492`, `:528`; `servicedial_test.go:142`, `:211`, `:235`, `:350`, `:523` | `g2_services.rs` (table in its header) |
| `clientops_test.go:25-65`, `:109`, `:263`, `:277`, `:289` | `g2_clientops.rs` |

The `g2_daemon`, `g2_services` and `g2_clientops` ports were drafted by a Codex `gpt-6.1-terra` (xhigh) task in this
worktree (19 of 22 scenarios); `daemon_test.go:308`, `services_test.go:461` and `servicedial_test.go:523` and the
header tables were added by the lane. Go internals no socket shows are left out and named at each test (traffic
counters, slot counts, the dashboard path, Go's 3 MiB payload).

Review round 1 regressions: `g2_daemon::a_cancelled_join_stops_dialing_during_its_retries` (`open_join`'s cancel
through a counting proxy; fails when the waits ignore it), `g2_services::service_dial_stream_and_early_bytes` now
checks both ends count 5 bytes each way under the relay (fails without the dialer's meter), `wiring_lifecycle` (fails
when the shared state is kept). The harness now owns every child before its readiness check, reaps daemons itself
(never by raw pid), bounds every CLI run, stops its listener threads with their owner and requires a forward's EOF.

Findings in Go itself (D4: for the Pen owner, no Go change here): a member leaving a mesh that it leaves with one other
member can be told "no member took the leave": the last member's zero-relay gate halts its uplink as soon as it merges
the leave and the relay closes the leaver's session 4404 before its `done` (go-go shows it; the G2 leave keeps a fourth
member). Under CPU load the race's 100 ms direct head start (`pathrace.go:54-61`) can let the relay win in Go and Rust
alike; G2 asks the direct path to win within five fresh attempts.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/6ed5ad53` | P2-2a-wire thread | `wiring/`, lane seams above, `up`, `pipe`/`forward` opener, G2 tests, T3 update, Windows job, this entry | see PR (2026-12-18) |

## Verification Proofs

On `goat/6ed5ad53` (macOS arm64 lane machine, 16 cores; Go oracle and relay built from this checkout):

- `cargo test --locked -p goat2-pen-node -p goat2-pen-cli` -> exit 0, three full runs in a row on `e71d8115d2`: 38 test
  targets, 235 tests, 0 failed (G2: `g2_mesh` 3, `g2_paths` 3, `g2_d7a` 4, `g2_daemon` 11, `g2_services` 9,
  `g2_clientops` 4; node `wiring_lifecycle` 1, `runtime::closes` unit 1).
- Repeat proof on `e71d8115d2`: 10 rounds, each running all six G2 test binaries at once (`RUST_TEST_THREADS=4`, six
  times the concurrency of `cargo test`) -> 60 of 60 runs passed. Earlier rounds on earlier heads found what is fixed
  above: the push hold (decision 3), the close order (decision 7), two timing-dependent test setups (an invite now waits
  for the inviter's uplink; the expired-invite founder keeps its uplink as Go's test founder), the CLI path race under
  load (`direct_path`) and the D7a result codes.
- Failing-before proofs: decision 3 (go-rust `leave` reported "no member took the leave"), decision 7 (2 of 36 revokes
  under load ended 4404; 0 of 72 after), decision 10 (both cancellation tests fail with the cancel removed), outgoing
  metering and `wiring_lifecycle` (each fails with its fix removed).
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings`, `cargo fmt --all -- --check`,
  `git diff --check origin/goat2...HEAD` -> exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --no-deps --locked | python3
  scripts/check-layers.py` -> `ok, 73 crates, 0 without a layer, 0 layer violations`. `pnpm check:ratchets` -> exit 0,
  `rust-file-lines-over-1000` 133 / 134 (the base's count; largest new production file `wiring/dial.rs`).
- Windows, `gh workflow run ci.yml --ref goat/6ed5ad53 -f lane=windows`: run 50252012205 on `c0751488a2` failed only
  Windows cross-lint on `verbs/pipe.rs`'s Unix-only `READER_CHECK_EVERY` (present on the base too); run 50256910497 on
  `ad7570c37a` after the fix -> success: Windows cross-lint, Windows unit tests and Windows Pen tests, whose cargo test
  now includes `-p goat2-pen-node` (its lib tests natively: 48 passed). Later commits change only `#[cfg(unix)]`
  tests, the session close (`sessions/secure.rs`), the shared-state hold (`wiring/mod.rs`) and this entry.
- NOT RUN: native Windows on the final head (the PR's `ci:rust-test`/`ci:rust-full` labels and the `lane=windows`
  route cover it).
- NOT RUN: G2's "wake after a forced clock jump" at process level (it needs the machine's clock moved; P2-C's
  `p2c_links` wake test covers it on a manual clock), and "two GOAT Dev hosts, one with `GOAT_PEN_IMPL=rust`, start a
  thread on each other over Pen" (host-level, outside this lane's crates).
- NOT RUN: Linux. The G2 tests are `#[cfg(unix)]` and need Go; `ci:rust-test` runs them on the PR.

## Review

Code review, Codex `gpt-6.3-astra` (high, default tier). A first attempt on `c0751488a2` was stopped by the provider's
content filter before it reported anything; it was asked again with a rephrased brief.

Round 1 on `c0751488a2`: CHANGES REQUESTED, 1 P1, 7 P2, 1 P3 (232 tests passed in its run). Taken: the P1 (decision
10), close ordering (decision 11), the addrs push, the ownership cycle, outgoing metering with two-ended assertions,
the harness cleanup and deadlines, the D7a assertions (the push result and the halted relay are asserted; the claim
is narrowed to what is observed), the winner cache (decision 12). Fixed forward: a relay change by membership
(`reconnect`, a join's new relays) and its forget of learned relays are two steps under the relay-change lock where Go
holds `relaysMu` across both (`control.go:420-431`, `ops.go:329-340`), so a relay learned in between can be forgotten
and relearned later (Open Gap 4).

Round 2, same reviewer (continued conversation), on `6d6ae3e44d`: **APPROVE**, 0 P0 and 0 P1; every round 1 finding
resolved or accepted for fix-forward (235 tests passed in its run). Its P2s taken after the approval: the daemon's own
task keeps the shared state while it runs (an embedder that drops `NodeLanes` after installing them keeps working
dialers; `wiring_lifecycle` now drops them before the run); a session's one close runs as a task of its own behind a
shared future, so a closer that is cancelled (a splice the registration gate ends) never cuts the frame short; the
harness's timeout names only the program (arguments may hold a token); the D7a batch reaches the Rust node only through
the Go member's explicit push (the relay stays down, so Go's own push on uplink-up cannot run first). Left: Open Gap 4,
the CLI's `traffic.report` from `pipe` and `forward` (Open Gap 5), and a P3 asking the cancellation tests to
synchronize on the relay's 4404 answer rather than the proxy's accept.

## Open Gaps

1. Windows native result of `goat2-pen-node`'s lib tests (Decision 8) is recorded in the PR.
2. The Go leave race and the direct head start under load (Findings) go to the Pen owner.
3. P2-G/P2-H/P2-I wiring (`addrs` desk, client and account admission, dashboard) lands with those lanes through
   `NodeLanes`.
4. (P2, round 1) Membership's relay change and P2-C's forget of learned relays: one transaction needs a hook that
   runs P2-B's config change under P2-C's relay-change lock (`links/ops.rs:130-159` already does it for `reconnect`).
5. (P2, round 2) Rust `pipe` and `forward` do not send Go's periodic and final `traffic.report` to their daemon
   (`pen/internal/cli/pipe.go:230-232`, `forward.go:222`); the daemon serves the op, nothing prints differently.
