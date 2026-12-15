# Board Wave 2 cross-lane glue and Cycle 08 load proof

## Goal

Close the three seams Wave 2 left open between the board lanes (C02-MCP, C02-WS, C03-Actor, C04-Bot,
C05-MeshHub), and measure Cycle 08 scenarios A to D with real numbers on a Linux lane machine:

1. A WebSocket live view never makes a parked board.wait look wakeable; only a wake listener does.
2. board.* on a board another machine owns is forwarded over Pen 2 (board/1) and fails closed.
3. A board post that wakes a bot passes the bot-to-bot flow guards (hop cap 4, three-bot ring,
   crossed messages, external boundary) and runs as internal board work (replySink = board).

## Baseline & Audit Evidence

- Baseline: branch goat2_board_w2_c04_bot (#6101) merged with origin/goat2 at 423286463b (has
  #6096 C02-MCP, #6097 C02-WS, #6098 C05-MeshHub, #6100 C03-Actor).
- Observed: pnpm check:ratchets host-core-src-lines 91427 / 91495 before any change.
- Inferred from code at 423286463b:
  - crates/goat2-host-mcp-dispatch/src/mcp/extra_dispatch/board/mod.rs gated parking on
    effects().listener_count() > 0, and C02-WS's BoardHub registers a plain listener, so a live view
    alone could turn parking on.
  - The goat2-board store's add_member re-enrolled a thread that left when called with
    ImplicitChild; only the MCP roster check prevented it.
  - No production code forwarded board.* to a remote owner, and no production code enrolled a
    remote launched child on its origin board (only the board_mesh_hub fixture added it by hand).
  - crates/goat2-host-core/src/core/actor/board_wake.rs delivered every board wake straight to the
    actor, so a bot target bypassed board_collab (no InternalBoard mark, no flow guards).
- Reported (coordinator, Windows run on origin/goat2): board_mcp a_wait_parks_only... failed on its
  listener_count() == 0 assertion because the actor-wake lane registers at host start (#6100).
- Reported (coordinator, iOS Release run on #6102): board wake inputs render as user chat bubbles.

## Decisions

- Wake listener: BoardEffectHub::register_wake_listener / has_wake_listener in goat2-host-ports;
  the actor-wake lane uses it; board.wait parks only when has_wake_listener(). C05's outbox nudger
  stays a plain listener (it pushes remote wakes; it does not deliver local ones). A test-support
  take_wake_listeners() lets board_mcp prove the refusal on a started host.
- Re-enrolment: the store refuses ImplicitChild for a thread with an earlier generation (defence in
  depth under the MCP check; explicit board.join stays the only way back).
- Remote routing lives in goat2-host-mcp-dispatch (board/remote.rs) and reuses host-bot's
  board_peer_rpc (open_and_handshake_peer_rpc, board_client_check, rpc_round_trip,
  board_response). Forwarded only when the owner has no local card and the caller's origin binding
  names that owner. unsupported_peer (non-retryable, nothing sent) for a peer without board/1; a
  synchronous wait is refused before dialing; the local park gate never runs for forwarded calls.
- The serving machine enrols a launched remote child once (HostBoardRuntime::enrol_remote_child,
  creating the owner's board in the owner's partition when needed; remote partition per
  remote_partition(full)), inside serve_board_call after admission and under the Hub write
  admission on a Hub bot's board.
- Bot wakes: BotRuntime::board_wake_admit (default Deliver) is called in hand_over; host-bot opens a
  root (person, host or non-bot author; waiter wakes) or a guarded hop. Review round 1 and 2 (P1)
  showed the author's current run is not the writer once it ends: the board.post handler now
  records the writing run and its standing (flow cursor, InternalBoard) per (board, request key,
  thread) before the post commits, never replaces a record, and takes it back when the post
  committed nothing new. A bot-authored event without a record (a restart) or a compacted event is
  refused as board_flow_unknown and the wake is closed, never re-rooted. Wakes to threads that are
  not bot conversations take no lock and no extra read.
- Board wake rendering: the host already accepts board wakes as from: system, exactly like PR watch
  and continuation wakes (now asserted in board_bot_collab and in the Cycle 08 B check). Web draws
  system inputs as system notices (apps/web/src/timeline/projectThread.ts system_notice branch); the
  iOS feed special-cases only PR watch system inputs and draws other createdBy: system inputs as a
  user bubble (apps/mobile/src/features/threads/thread-feed/renderMessageEntry.tsx). The fix is a
  mobile client change (fold system wakes like web) with its own simulator evidence; this host lane
  leaves apps/mobile untouched.
- host-core budget: net production lines 91427 -> 91475 (ceiling 91495), the hook, the wake-listener
  call, the board_rpc enrolment and capabilities::board_partition (shared with the MCP access code).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_board_c08_glue_load | W2-Glue + C08 lead (lidge) | seams 1-3, review fixes, Cycle 08 harness | merged head 1c6d2391ca, PR head in the PR (2026-12-15) |

Commits: eee0f2c571 (seam 1), 6bb5897446 (seams 2 and 3), 59aeb8e003 and 2f8148f434 (review P1
fixes), 36a085c4c5, a81177b2e1, c7045cb382 and 16890d7708 (Cycle 08 harness), 1c6d2391ca (merge of
origin/goat2 with #6101, #6102, #6103).

## Verification Proofs

Independent review (codex gpt-6.1-terra, high, read-only, two rounds): round 1 found one P1 (a bot
wake attributed to the author's current run, re-rooted after it ended) and two P2s; round 2 found
the P1 not fully closed (the run's cursor and internal mark are cleared when it ends; a replay could
replace the record) plus two harness P2s (A's metric name, D's convergence window). The lead fixed
the round-2 P1 in 2f8148f434 with red-first tests and both harness P2s; the P2s on the product are
Open Gaps 1 and 2. No third round (review rule: at most two).

Red-first (each run against the code with the wiring removed, then restored):

- goat2-board store_basics a_child_that_left_is_never_enrolled_again_implicitly: failed without the
  store guard (store_basics.rs:532), passes with it.
- board_mesh_hub remote_board_mcp_post_and_read: with the forwarding hook disabled the remote post
  failed not_found ("no such board"); passes forwarded, starting from an unenrolled worker.
- board_bot_collab (seam 3, by the delegated child before wiring): root failed UserChat !=
  InternalBoard, ring delivered one unwanted input, hop cap had no flow cursor.
- board_bot_collab a_bot_post_without_its_run_on_record_wakes_no_bot: with the old re-root fallback
  the bot got 1 wake; 0 now.
- board_bot_collab a_ring_post_handed_over_after_its_run_ended_is_still_refused: with admission
  reading the run's live standing A got 1 wake; 0 with the recorded standing.

Green (RUST_TEST_THREADS=4, debug, on the merged head 1c6d2391ca):

- cargo test -p goat2-board -p goat2-host-peer: all pass (store_basics 19 and the other suites).
- cargo test -p goat2-host-ports board: 13 pass; -p goat2-host-bot board: 12 pass.
- cargo test -p goat2-host --test board_mcp 5, --test board_mesh_hub 10, --test board_bot_collab 10,
  --test board_actor_wake 12, --test board_ws 5, --test board_cycle08 3 (+4 ignored full runs).
- cargo clippy -p goat2-board -p goat2-host-peer -p goat2-host-ports -p goat2-host-core
  -p goat2-host-bot -p goat2-host-mcp-dispatch -p goat2-host-ws --all-targets -- -D warnings: clean;
  cargo clippy -p goat2-host --test board_cycle08 --test board_mcp --test board_bot_collab: clean.
- cargo fmt --all -- --check, pnpm check:ratchets (host-core 91475 / 91495), python3
  scripts/check-layers.py --manifests, node scripts/check-discipline.ts origin/goat2 HEAD: 0 findings.

Cycle 08 full measurements:

Machine: lidge (Linux, 16 cores, 30 GiB RAM); release profile;
\`RUST_TEST_THREADS=4 cargo test -p goat2-host --release --test board_cycle08 -- --ignored --nocapture --test-threads=1\`.
Runs: run 1 on a81177b2e1 (load average 11.6 before, from the preceding build), run 2 on c7045cb382
(load average 1.8 before), run 3 (A and C) on the merged head 1c6d2391ca. The board crates are byte-identical between c7045cb382 and the merged
head 1c6d2391ca (the merge brought only #6102 mobile and #6103 web UI); later commits touch only
the harness and this devlog. Each metric's definition is in the doc comment of its scenario file
(crates/goat2-host/tests/board_cycle08/).

| Scenario | Metric | Measured | SLO | Pass |
|---|---|---|---|---|
| A (run 3) | threads preserved | 1134 / 1134 | = 1134 | yes |
| A | board/ folders created | 0 | = 0 | yes |
| A | historical wakes | 0 | = 0 | yes |
| A | board startup scan (owed wakes), median / p95 over 42 opens | 1.02 / 1.33 ms (runs 1, 2: 0.99 / 1.27, 0.99 / 1.62) | < 50 ms | yes |
| A | upgrade open vs reopen of the same copy, median / p95 over 21 pairs | 43.8 / 47.6 ms (runs 1, 2: 46.0 / 47.7, 42.9 / 50.2) | reported only | n/a |
| A | of that delta: store open / outside the store open (median) | 2.7 / 41.3 ms (outside p95 44.7) | reported only | n/a |
| A | upgrade open / reopen median | 86.9 / 43.0 ms | info | |
| B (run 2; run 1 same) | producers | 82 (12 x 5 + 12 + 5 + 5) | = 82 | yes |
| B | events in the 59.9 s window | 984 | info | |
| B | root wakes: steer-all vs board | 984 vs 18 (18 root runs) | | |
| B | root wake reduction | 98.2 % | >= 90 % | yes |
| B | root rho (2 s per root turn) | 0.60 (steer-all 32.8) | <= 0.70 | yes |
| B | board.post p95 / p99 (984 calls) | 2.42 / 2.68 ms (run 1: 2.00 / 2.65) | <= 20 / 50 ms | yes |
| B | board.read p95 / p99 (246 calls) | 1.19 / 1.44 ms (run 1: 1.32 / 1.45) | <= 10 / 30 ms | yes |
| B | lost events / duplicate events / duplicate deliveries | 0 / 0 / 0 | = 0 | yes |
| C (run 2) | events recovered over the socket (with a mid-stream reconnect) | 10000 / 10000, 0 duplicate frames | = 10000 | yes |
| C | ingest throughput | 1914 ev/s | >= 1000 ev/s | yes |
| C | visible WS delta, request to frame (upper bound), p95 / p99 | 17.4 / 37.1 ms | <= 100 / 250 ms | yes |
| C | visible WS delta, commit to frame (lower bound), p95 / p99 | 16.4 / 36.4 ms | info | |
| C | cursor reconnect recovery | 41 ms | <= 2 s | yes |
| C (run 3) | RSS soak: start / end over 600.0 s at 5.0 posts/s (3001 posts, one live socket) | 356.3 / 367.8 MiB | info | |
| C (run 3) | RSS growth, least-squares slope over 5 s samples | 219.0 MiB/hr extrapolated | <= 5 MiB/hr | NO |
| C (run 3) | stream on the merged head: recovered / throughput / WS p95, p99 / reconnect | 10000 / 2209 ev/s / 13.3, 35.0 ms / 41 ms | as above | yes |
| D (run 2) | posts acknowledged through the move (as Hub writes) | 109 (97 on the old Hub, 11 on the new, 1 before load) | info | |
| D | duplicate wakes of the remote member | 0 (109 wakes) | = 0 | yes |
| D | lost events | 0 | = 0 | yes |
| D | dual Hub owners: samples with both desktops claiming the Hub | 0 of 1009 | = 0 | yes |
| D | writes the old Hub admitted after the new Hub admitted one | 0 | = 0 | yes |
| D | post-transfer convergence (move return to all prior posts on the new Hub and woken) | 0.003 s | <= 10 s | yes |
| D | move duration / new Hub's first admitted write after the move | 22.2 s / 16.5 s | info | |

Notes on what these runs found:

- The board's per-member rate limit (20 posts per 5 minutes) applies to every member author,
  owners included; B stays under it (12 posts per producer per minute), C streams as the person
  and D writes as the person for that reason.
- D: Hub writes are refused (retryable) for the whole move and for about 16.5 s after the switch
  returns (397 refused attempts at 100 ms), so a Hub bot's board takes no writes for about 39 s
  in a move. Nothing is lost or doubled; it is an availability gap (Open Gaps).
- C: memory is not flat under a steady 5 posts/s stream. The process grew 11.5 MiB over 3001 posts
  (about 3.9 KB per post). Known per-post state the board keeps in memory: an idempotency entry for
  24 hours (crates/goat2-board/src/store/handle.rs idempotency, IDEMPOTENCY_WINDOW_MS) and an
  event index entry per event (crates/goat2-board/src/state.rs events); neither alone explains
  3.9 KB per post, and the heap was not profiled. The SLO is missed and reported as such.
- A: the first open of pre-upgrade data takes about 44 ms longer than a reopen; only 2.7 ms of it
  is the store open, the rest is elsewhere in Host::open and Host::start (not profiled). The board
  subsystem's own startup work is about 1 ms. No pre-board build was measured, so the delta is
  reported and the < 50 ms SLO is held to the board's own work.

NOT RUN: a soak longer than 600 s; a heap profile of the C soak; cargo test --workspace and cargo clippy --workspace (the opt-in CI labels ci:rust-test and
ci:rust-full run them on the PR); the Windows and macOS cross-OS runs; a mobile simulator run (no
apps/mobile change).

## Open Gaps

1. P2 (review): a remote child's first call that is a read on a Hub bot's board is not enrolled
   (enrolment needs the Hub write admission, which reads do not take); it is enrolled on its first
   write. Next step: take the admission for the enrolment only.
2. P2 (review): a wake held by board_wake_admit (Hold: flows file unwritable, store read error)
   stays owed and is handed over again only at the next start or a tombstone. Next step: a bounded
   periodic reconciliation of owed wakes.
3. Mobile client: render from: system board wakes as a quiet system row (see Decisions).
4. Local board.* writes on a Hub bot's board do not take the Hub write admission (only remote board
   calls do); Scenario D measures a move with writes that take it. Next step: gate local writes on
   Hub bot boards the same way.
5. A Hub move refuses Hub writes for its whole duration plus about 16.5 s after it returns (D);
   next step: find what holds the new Hub's write admission after the switch.
6. Scenario A has no pre-board baseline build; it reports the first-open delta (about 44 ms, 41 ms of
   it outside the store open, not profiled) and holds the board's own startup work to the SLO. Next
   step: profile the first Host::start on pre-upgrade data, or measure a pre-board build.
7. Cycle 08 memory SLO missed (not a correctness bug): RSS grows about 219 MiB/hr extrapolated (3.9 KB
   per post) under a steady post stream (C). Next step: heap-profile c08_c_full (dhat or heaptrack)
   and bound what the board and the WS fan-out keep per post.
