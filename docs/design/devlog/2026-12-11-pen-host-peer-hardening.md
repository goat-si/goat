# Pen host-peer hardening (Companion Pen Hardening PR #3)

## Goal

The Rust host side of Pen 2 stays connected through the transient faults a forensic audit found. A snapshot watch
reopen no longer stops the whole run. A clean `goat2-pen` exit without a stop marker restarts Pen. Mux streams release
their sockets and always answer pings. The dial gate stays bounded. Relayed peers are no longer shown as GoatOff after
one slow dial. Peers learn this host's relay telemetry. A failed LAN bind is retried.

Scope stays out of `pen/`, `apps/mobile/` and `crates/goat2-host-mesh/src/pen_links/card_source.rs` (PR #5180 owns
those).

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `df1717c909` (2026-12-11). Findings are from the audit brief and were confirmed by reading
the code at that commit and by a RED test for each bug (observed, see Verification Proofs):

1. [P0] `crates/goat2-host/src/pen_service.rs` (snapshot arm of `session`): a watch reopen slept inside the
   `select!` arm, blocking every other branch, then `watch_snapshots(node).await...?` ended the run on one failed
   open, and `spawn_woken` waited `RETRY` (30 s) before registering again. `support.rs` `node_info` dropped
   `snapshot.relays[].uplink`, so invites could name a relay without an uplink first.
2. [P0] `crates/goat2-host/src/pen_supervisor.rs`: every exit 0 entered a standby loop that only ended when a stop
   marker appeared and then vanished, or an external Pen answered. An exit 0 with no marker left Pen Stopped until
   the host restarted.
3. [P1] `crates/goat2-host-mesh/src/pen_links/mux_conn.rs`: when the reader ended, the writer kept the sink, and so
   the socket, until idle reap. Pongs used `try_send` on the 64-deep request queue and were dropped when it was
   full.
4. [P1] `crates/goat2-mesh/src/connect.rs`: each slot's 5 s hold timer was a detached task that `DialSlot::drop`
   never aborted, and the hold freed capacity without any cap on live dials. Callers in `pen_links` hardcoded
   `DialRank::Direct`.
5. [P1] `pen_links.rs` `HOST_STATUS_RPC_TIMEOUT` (3 s) bounded the cold mux dial plus the request, and one timeout
   flipped a relayed peer to GoatOff.
6. [P1] `crates/goat2-host-ws/src/ws/peer/{feeds.rs,mux.rs}` sent `relay_telemetry: None`. `pen_links/tasks.rs`
   wiped the cached 24 h relay sample on one Pen error.
7. [P1] `crates/goat2-host-kit/src/lan_switch.rs` `needs_set` never retried a failed lan listener.
   `crates/goat2-host/src/pen_lan.rs` ran `keep_rendezvous` only after `direct.set` returned. The switch kept
   the last run's report after the run ended.

## Decisions

- Lead (this lane): failed watch opens retry under the existing `Reopens` floor and burst limit (8 in 60 s), and only
  a burst ends the run.
- Final review r1 and r2 (Terra, P1): the run serves on the last member list while the watch is reopened. Fix:
  `SNAPSHOT_STALE_LIMIT` (15 s). Without a fresh snapshot by then, the run ends and every stream it admitted closes.
  Before this change, a reopened watch that stayed silent kept the list stale indefinitely. While the list is stale,
  new member and `goat2-raft` deliveries are refused (`goat2_host_mesh::pen_snapshot::refused_while_stale`), and
  phones and pairings stay admitted. Existing streams of a member removed during the window last until the limit.
  Clearing `PeerAccess` on every gap was rejected: every open stream re-checks `peer_may` and would close on each
  benign gen gap, which is the lane D G1b/G1c regression. The owner can decide whether to add a
  "deny requests, keep streams" mode to `PeerAccess`.
- Ratchet `goat2-host-src-lines`: `pen_lan` moves to `goat2-host-mesh` (re-exported as `goat2_host::pen_lan`), and the
  snapshot helpers move to `goat2_host_mesh::pen_snapshot`. `crates/goat2-host/src` drops from 14355 lines to 14261.
- Relay uplink loss detaches the card link and attaches it again (cards and cursor kept), and closes the peer's
  pooled mux stream. This uses the capacity-eviction path in `pen_links/reconcile.rs`. Loss means a relay that was
  `up` in the previous snapshot and is not `up` now. A relay that stays down does not keep retiring links.
- Invite relay order: `node_info` sorts the relays with an uplink first, stable within each group. `phones.rs`
  keeps its allow-list, dedupe and two-relay cut.
- Bind retry: `BindRetry` (pure, in host-kit) waits 2 s first, doubles up to 60 s, and gives up after 8 attempts.
  A change of mode, a lease or an opened listener starts it over. Pen reopens the listener on a repeated
  `direct.set lan` while none runs (`pen/internal/daemon/direct.go` `setDirect`, read only).
- `direct.set` errors back off from 1 s, doubling to 30 s (was a flat 30 s).
- Host status: `HOST_STATUS_DIAL_TIMEOUT` (10 s) covers opening a stream. The 3 s round-trip budget applies on an
  open stream (`mux.rs`). The dial stays single-flight per peer through `dial_locks`. It runs in the caller's
  future rather than detached, and the caller's budget (dial plus round trip) bounds it. A member shows GoatOff after
  two unreachable outcomes in a row. An applied status, a connect or a new incarnation resets the count.
- Supervisor: standby only when `stop_marker_present` or `external_service_installed` is true at exit. An unmarked
  exit 0 takes the normal restart path with backoff. This replaces the old test
  `clean_exit_zero_stays_stopped_and_does_not_respawn`, which encoded the bug.
- Two existing `pen_links_tests.rs` tests now follow the two-failure contract.
  `out_of_order_concurrent_status_rpcs_keep_newer_observation` seeds one earlier failure in each direction, so the
  late-reply fence is still what decides the outcome.
  `saturated_dial_gate_does_not_poison_healthy_unlinked_peer_to_goat_off` part 2: the request now outlasts the 5 s
  gate hold and dials once (`opens == 1`, still Online). Part 3: the second refusal in a row shows GoatOff
  (`opens == 2`).
- Delegation: slices were sent to Codex `gpt-6.1-terra` at high effort. S3 (mux and telemetry) and the dial-gate
  and relay-rank parts of S4 landed from children. The lead finished S1, S2, S5 and bug 5 after the children stopped
  on cold Windows compiles or file-ownership limits.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_pen_host_peer_hardening` | Opus lead | all 7 bugs | `dafcc45aca` (code) + devlog (2026-12-11) |

Commits on `df1717c909`: `b8ee848e73` (dial gate cap and timer abort), `51590c7e86` (LAN bind retry, rendezvous
decoupling, supervisor exit 0), `f0305762b6` (relay dial ranks), `e2bf1f556e` (snapshot reopen, relay uplink, host
status budgets), `d54e9792b9` and `bd6b42f0bf` (mux tasks and Pong, relay telemetry, sample cache), `ba4fed2bcb`
(pen_lan move, unix fake fix), `03012ee639` (unix relay sample test), `a605ab1bdc` (stale limit), `dafcc45aca`
(refuse member streams while stale, pen_snapshot move).

## Verification Proofs

RED: each new test was run against unfixed code (the code at `df1717c909`, behavior-preserving refactors, or a no-op
stub of the new method) and failed with the line shown. GREEN: the same test passes at the branch head.

| Bug | Test | RED line |
|---|---|---|
| 1 reopen | `pen_service::tests::a_watch_that_cannot_be_opened_again_at_once_keeps_the_run` (unix, macOS) | `not applied: None` with the old `pen_service.rs` (the run ended and `Phones::detach` cleared the node) |
| 1 stale limit | `pen_service::tests::a_member_list_that_stays_stale_ends_the_run` (unix, macOS) | `the run ended once its member list stayed stale: Elapsed(())` after 25 s with the `03012ee639` session code |
| 1 stale admission | `pen_snapshot::tests::a_stale_member_list_refuses_new_member_streams_only` | new helper, regression guard |
| 1 invite order | `pen_service::tests::the_invite_node_info_names_relays_with_an_uplink_first` | `left: [a, b, c, d]` vs `right: [b, d, a, c]` |
| 1 relay loss | `pen_links::relay_uplink::tests::a_link_on_a_relay_that_lost_its_uplink_dials_again_and_others_stay` | `left: []` vs `right: [A]` (no-op stub) |
| 2 | `pen_supervisor::tests::unmarked_exit_zero_restarts_after_backoff` | `unmarked clean exit must restart left: Stopped right: Backoff` |
| 3 | `mux_conn_s3_tests` (reader exit, full queue) | `writer must stop when reader exits`; `ping must receive a pong despite a full request queue` (`Err(Elapsed(()))`) |
| 4 | `connect_s4_tests` | `dropped_slot_cancels_hold_task` left 2 right 1; `a third live dial exceeded the cap` |
| 4 ranks | `pen_links_s4c_tests::unlinked_status_probe_prioritizes_direct_over_relay` | relayed A admitted before direct B |
| 5 | `pen_links_s4c_tests::{slow_status_dial_has_its_own_budget,status_unreachable_requires_two_consecutive_failures}` | `fetch_host_status_for_member(...).is_ok()` failed; `first failure must not mark unreachable` |
| 6 | `peer_relay_s3_tests`, `relay_sample_s3_tests` | telemetry `bytesIn` Null vs 42; cache None vs `Some({peer: 42})` |
| 7 | `pen_lan::tests::{a_failed_lan_listener_is_asked_again_with_backoff_until_it_opens, a_listener_that_keeps_failing_is_asked_a_bounded_number_of_times, a_failed_direct_set_is_retried_with_exponential_backoff, a_stalled_direct_set_never_holds_up_the_code_join_rendezvous, a_run_that_ends_forgets_what_its_pen_reported}` | `sets 0, direct Some("failed")`; `0 retries`; `sets 1, direct Some("off")`; rendezvous 0; stale `("failed", ..., "relayless")` |

Code verified at `dafcc45aca` (the devlog-only commit on top changes no code):

- Windows (this lane's machine): `cargo fmt --check` -> 0. `cargo clippy -p goat2-mesh -p goat2-host-mesh -p goat2-host-kit -p goat2-host-ws -p goat2-host -p goat2-host-ports -p goat2-host-core --all-targets -- -D warnings` -> 0.
  `cargo test --lib`: goat2-mesh 188 passed; goat2-host-mesh 197 passed, 1 ignored; goat2-host-kit 191 passed,
  1 failed (`chromium::tests::cache_roots_put_the_override_first_and_drop_duplicates`, untouched file, passes on
  macOS); goat2-host 60 passed, 3 failed (the base failures under Open Gaps).
  At `03012ee639`: goat2-host-ports 189 unit + 1 integration passed; goat2-host-ws 278 passed, with 2 resume tests
  skipped (they hang on Windows, untouched code); goat2-host-core 1339 passed, 2 failed (`skill_list_uses_worktree_cwd...`
  hits a Windows file-sharing violation at `remove_dir_all`; `fleet_home_http_routes...` passes on its own).
  host-ws, host-ports and host-core did not change after `03012ee639`.
- macOS (mesh peer, shared review worktree) at `dafcc45aca`: the same clippy over 7 crates -> 0 (this lints the
  unix-only code). goat2-host `pen_service:: pen_supervisor::` 39 passed; goat2-host-mesh 238 passed, 1 ignored,
  with `pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once` skipped (it hangs at the base on that
  Mac); goat2-host-kit 199 passed; goat2-mesh 188 passed.
- `pnpm check:ratchets` -> 0 (`goat2-host-src-lines` 14261 / 14355). `pnpm check:parity` -> 0 findings.
  `node scripts/check-discipline.ts df1717c909 HEAD` -> 0 findings. Node 22.14 needs
  `NODE_OPTIONS=--experimental-strip-types` to run these.
- NOT RUN: `cargo test --workspace`; the full goat2-host integration tests (`crates/goat2-host/tests`); Linux;
  `scripts/disk-preflight.sh` (bash; this Windows machine had 750 GB free); CI on the PR head (pending when this
  entry was written).

## Open Gaps

- P3: the cold mux dial is not detached. A caller that gives up after its 13 s budget cancels a dial in flight, and
  the next caller dials again (still single-flight).
- P3: `MuxPeerConn`'s writer no longer sends a WebSocket Close frame when it stops, because the socket is usually
  dead by then. The peer sees EOF instead.
- P2 (owner decision): existing streams of a member removed while the member list is stale last until
  `SNAPSHOT_STALE_LIMIT` (15 s). Denying their requests sooner needs a "deny requests, keep streams" mode in
  `crates/goat2-host-peer/src/access.rs` `PeerAccess`.
- Pre-existing on Windows at `df1717c909`, not touched here: `pen_supervisor::tests::{a_persons_down_during_the_catch_up_keeps_pen_down, external_pen_attaches_when_current_and_restarts_only_when_strictly_older, external_pen_without_service_dial_is_replaced_and_reported}`
  time out at `tests.rs:160`. This was observed with the supervisor fix reverted.
- On Windows, in files this PR does not touch (not rerun at the base): `goat2-host-kit`
  `chromium::tests::cache_roots_put_the_override_first_and_drop_duplicates` and `goat2-host-core`
  `skill_list_uses_worktree_cwd_and_ignores_main_checkout_when_removed` fail, and the `goat2-host-ws` resume tests
  hang. On macOS, `pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once` hangs, and it also timed out
  at the base.
