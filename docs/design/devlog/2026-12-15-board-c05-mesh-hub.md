# Board W2 C05: boards across machines over Pen 2 and through a Fleet Hub move

## Goal
A thread a host launched on another machine can use its launcher's board over Pen 2, a waiter or
mention of such a remote member is woken by a durable push (no long-polling across machines), and a
Fleet Hub move (#6039) carries a Hub bot's busy boards with one authoritative owner at every point
(backlog rows P0-04, P0-06).

## Baseline & Audit Evidence
- Baseline: board wiring #6088 (`Host::board()`, merged into `goat2`); lane branch
  `goat2_board_w2_c05_mesh_hub`, `origin/goat2` `7e05526571` merged in before the PR.
- Observed: the peer router holds `Arc<dyn WsHost>`, with no way to the concrete `Host` (ledger, board,
  thread mailbox), so a board receiver cannot live in goat2-host-ws; it is host-core
  `mcp/remote_dispatch/board_rpc.rs` behind one `peer_dispatch.rs` branch.
- Observed: Hub replication is driven by the Hub's dirty mark, which only bot-write admission
  (`begin_bot_write`) sets; a board write outside it would leave the Hub's copy stale for a move.
- Observed: after an online Hub switch the old Hub is thawed as a plain member, not durably frozen;
  only the Ready Pool owner may act for the Hub's bots.
- Observed: goat2-host-mcp-dispatch (the `board.*` tool router) depends on goat2-host-core, not
  goat2-host-bot.

## Decisions
- `board/1` (`MESH_CAP_BOARD`, in `MESH_CAPABILITIES`) with typed `PeerRpcBody::BoardCall{callerThreadId,
  call: BoardPeerCall}` and `BoardPushWake{wake}`, classified `RemoteDispatch` and not agent writes.
  A sender checks the hello first (`board_client_check`): a peer without `board/1` is sent nothing and the
  caller gets `BoardPeerError::UnsupportedPeer` (`unsupported_peer`); older peers decode `PeerRpcBody` closed.
- Board calls: the caller must be a thread this host launched on the Pen-proved asker (dispatch ledger);
  it acts as `personal` from a full peer and `external` from a worker (`remote_partition`), and the board
  checks membership. A synchronous wait (`untilAnswerTo`) never crosses machines. Calls that can write
  (a wait included: it parks a durable waiter) on a Hub bot's board run under `begin_bot_write` and are
  refused, retryable (`board_frozen`), while it is closed.
- Push wakes: the wake id names the woken thread and its waiter or mention, never the board or the
  sender, so a resend after a lost answer, a restart or a Hub move is the same wake. The receiver checks
  its launch binding, then under one lock: receipt check, delivery into the thread as a system input
  keyed `board-wake:<id>` (skipped when that input is already in the log), receipt write, answer. A
  duplicate still records its Hub generation; an older generation is refused (`stale_generation`).
- Sender: `auto_hub/board_wake.rs` reconciles the store's pending waiters and deliveries of remote
  children (dispatch ledger) into the durable outbox (`<data>/board-mesh/outbox.json`) on every committed
  wake or mention and every 5 s; sends with backoff (1 s to 60 s, 64 sends), expiry, revocation and dead
  letters; after an answer it closes the waiter or marks the mention accepted. A Hub bot's board wakes
  only from the Ready Pool owner while its bot writes are open, each wake carrying the Hub cluster and
  generation; imported wakes are gated the same way.
- Hub move: the manifest gains `boards` (serde default, omitted when the moved conversations have none,
  so such manifests stay what an older Hub reads; an older Hub refuses one with boards instead of
  dropping them). It carries each moved board's journal (the authoritative record: events, memberships
  with `joinedAtSeq` and `membershipGeneration`, waiters, delivery receipts, plan, wake policy in the
  header), read as the journal's recovery reads it, free text redacted, keys sorted, SHA-256 checked at
  stage; plus the outbox entries of those boards and the receipts of the moved threads. Activation
  writes the renamed journals create-only (thread ids renamed only in `boardId`, `threadKey`,
  `ownerThreadId`, `principalKey`) and imports wakes all-or-none, before the `active` receipt.
  `barrier::flush` also writes board snapshots.

## Review
- Round 1 (gpt-6.1-terra high, on `d2fd8730fb`): FAIL. Fixed in `c21034ea3f`:
  P1 a parking wait skipped the Hub write admission; P1 a duplicate did not raise the generation
  fence; P1 capture dropped a complete final record without a newline; P1 a full outbox silently
  dropped moved wakes; P2 rename touched free text. Each has a regression test.
- Round 2 (same reviewer): FAIL. Fixed in `bb139e360d`: P1 imported wakes were not gated on Hub ownership; a moved wake
  matching a local dead letter was skipped; the generation 3 -> 5 -> 4 regression had not landed (it
  is in `receivers_refuse_older_hub_generations_unbound_threads_and_expired_wakes` now).
- Not fixed in this lane (cross-lane, two-round limit reached), see Open Gaps 1 and 2.

## Verification Proofs
On the lane head after merging `7e05526571`:
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-peer -p goat2-host-ports -p goat2-host-bot -p goat2-host-ws --lib`
  -> 78, 362, 278 and 496 passed, 0 failed (host-ws: 1 ignored, unchanged).
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test board_mesh_hub --test fleet_auto_hub --test remote_dispatch_pen2`
  -> 6, 1 and 136 passed, 0 failed. `board_mesh_hub`: calls and a push wake over `board/1`; an older peer
  gets no frame (dead letter `unsupported`); lost answer, receiver restart and sender restart deliver each
  wake once; expired and revoked wakes dead-letter; older generation, unbound thread and expired wake
  refused; online Hub switch keeps events, membership and the parked waiter, the old Hub refuses Hub
  writes and never attempts its old bot board's wake.
- `cargo clippy -p goat2-host-peer -p goat2-host-ports -p goat2-host-core -p goat2-host-ws -p goat2-host-bot -p goat2-host --all-targets -- -D warnings`,
  `cargo fmt --check`, `check-layers` (67 crates, 0 violations), `pnpm check:ratchets` -> exit 0.
  host-core production lines +74 (`board_rpc.rs` 70, `peer_dispatch.rs` +3 to 997, `remote_dispatch.rs` +1);
  Inner fields 50/50, locks 19/20, internal deps 34/34, resident prompt +0.
- NOT RUN: a Windows build; a remote child calling `board.*` through its real MCP tool (Open Gap 1).

## Open Gaps
1. The `board.*` MCP tools (lane C02-MCP, `goat2-host-mcp*`) do not route a board owned on another machine
   yet. The client is `open_and_handshake_peer_rpc` + `board_client_check` + `rpc_round_trip` +
   `board_response` (goat2-host-core and goat2-host-peer, all public); host-core had 1 line of budget left,
   so this lane did not add a host-core wrapper. Remote board tools are not end to end until C02 lands it.
2. Dispatch ledgers and receivers' launch bindings do not move with a Hub (true for all remote work of
   Hub bots today). After a move it fails closed: the old Hub holds its old bot boards' wakes and refuses
   writes there, the new Hub has no route, so a remote child's waiter on a moved board times out.
   Moving the launch relationship (both sides) is a follow-up of #6039.
3. Local board writes on a Hub bot's board from the MCP and WebSocket paths (lanes C02) should take
   `begin_bot_write` like remote calls do, so the Hub's copy replicates and the cutover freezes them.
