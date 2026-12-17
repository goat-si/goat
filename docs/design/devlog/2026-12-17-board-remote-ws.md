# Remote thread boards over Pen 2

## Plan and trust audit

Start at contract commit `c11c09cf49` on `e75a058c83`. Exercise the existing two-host
harness first, including an agent post, person reads and writes, live updates,
a cut wire, old and offline targets, untrusted roles and second-hop refusals.
The harness calls the viewer A and the owner B.

* Keep the committed wire shape. Advertise viewer support in host status and
  negotiate the owner's board capability on the bound panel stream itself.
  A missing capability must fail before sending a board request.
* Route explicit self locally. For another machine, keep one bounded link per
  device per UI connection. Share the watch and action budgets with local boards.
  Keep command IDs intact, label updates and discard stale subscription traffic.
  On loss, answer pending requests, release slots and prompt a fresh subscription.
* Require the owner's bound device and ControlThreads for every board request
  (`crates/goat2-host-ws/src/ws/peer/mod.rs:346-352`). Reject all further
  routing. Use the owner's local person service, including write fencing. End
  board streams on revocation, even when settings access survives.
* `crates/goat2-host-ws/src/ws/peer/thread.rs:154-172` calls the ordinary
  transcript feed. Its local flag gates prompt suggestions and screen relay
  (`crates/goat2-host-ws/src/ws/thread_feed.rs:97-103,245-249,321-323`).
  There is no peer transcript text filter to apply to board data. Neither local
  extra is part of a board response.
* Follow remote SubscribeThread and SendInput in
  `crates/goat2-host-ws/src/ws/phone_policy.rs:209-210,289-290`. Read scope
  covers watches and queries, operate scope covers mutations, and unsubscribe
  is session control. Propagate phone authority and recheck it at peer writes.
* Use cursor_expired for link-loss resync. Web recognizes it in
  `apps/web/src/features/board/boardModel.ts:130`. Mobile restarts on every
  resync in `apps/mobile/src/features/board/useMobileBoard.ts:162`.
* Verify the two-host and local suites, related host integrations, contracts,
  peer, WS and FFI suites, all-target Clippy, formatting and whitespace. The
  parent lane owns independent review and integration before merge.

## Regression evidence

* `90c8f2af26` contains the test alone. `cargo test -q -p goat2-host --test remote_board`
  exited 101 on the contract baseline. `crates/goat2-host-ws/src/ws/feeds_status.rs:309`
  lacked remote_board and `crates/goat2-host-ws/src/ws/board.rs:280,291,474`
  lacked machine. Cargo reported `could not compile goat2-host-ws (lib) due to 4 previous errors`.
* After only the constructor and pattern fixes (local board frames only,
  remote_board false) and the bound test host's board delegation, the same
  command exited 101 with `test result: FAILED. 1 passed; 7 failed; 0 ignored`.
  Status returned null for remoteBoard, the second hop returned an uncorrelated
  bad_frame, and five requests timed out waiting for a command_result. Phone
  policy passed already.
* `fb578cf8ba` includes the harness delegation, constructor fixtures and the
  additional four-action test. A held dial makes the fifth remote and local
  actions compete against exactly four pending requests. The test releases
  the dial and checks all four answers and one open.

## Implementation

* `crates/goat2-host-peer/src/peer.rs:91,425` advertises ui_thread_board/1.
  The viewer reads the stream's own hello in
  `crates/goat2-host-ws/src/ws/peer_open.rs:53-87,113-132`. This stream needs
  no RPC handshake flag or separate capability probe on a successful dial.
  FFI consumes the inner BoardUpdate in `crates/goat2-client-ffi/src/board_ffi.rs:762,885`,
  so machine routing stays outside that projection.
* `crates/goat2-host-ws/src/ws/peer/panel_stream.rs:100-117,155-172,871-872`
  creates a hub only for authorized board traffic. It drops the stream's
  subscriptions and hub before closing the socket. The guard also runs during
  a blocked panel write in `crates/goat2-host-ws/src/ws/peer/panel.rs:30-38,273-283`.
  Revocation ends the stream even if the peer can still manage settings.
* `crates/goat2-host-ws/src/ws/connection.rs:103,276,593-599,762-763` serializes
  routing and peer events in one UI loop. Only the worker waits for UI queue
  drainage. Each watch tags its queued updates so replacing it or unsubscribing
  retires them immediately. The last reply with no watches closes the link.
  A worker ID keeps late frames from an old link out of a new one.
* `crates/goat2-host-ws/src/ws/remote_board.rs:65-173,204-347,350-443`
  correlates answers, tracks confirmed watches, bounds replacement requests,
  checks authority and handles silence and unanswered commands separately.
  A lost action is never replayed by the proxy. Unsubscribe stays idempotent
  even when the peer cannot be reached.

## Corrections during verification

Clippy and contracts caught duplicate remote_board defaults in two contract
test fixtures. `db1f47d6a9` removed the added duplicates. Both fixtures match
`c11c09cf49` byte-for-byte. The first combined host test run stopped in
`disk_read_is_rechecked_after_waiting_for_a_start_slot` at
`crates/goat2-host/tests/admission.rs:768` (23 passed, 1 failed). The full
admission file passed unchanged with four test threads. The cause of that
first failure was not isolated.

With transport commit `2b711ead98`, eight remote board tests passed and the
post returned busy with "board write admission unavailable". The harness had
inherited the default denial in `crates/goat2-host-ports/src/api.rs:779-784`.
`c201dfec13` delegates both write admission and partition lookup to the actual
owner in `crates/goat2-host/tests/remote_settings_support/mod.rs:89-103`.
The production guard and the person-author assertion are unchanged.

## Final verification on c201dfec13

The same admission assertion failed again in a concurrent four-thread run.
The final combined invocation used one test thread, with all five files and
no test edits or exclusions. The earlier failures remain unexplained.

| Command | Result |
| --- | --- |
| `cargo test -p goat2-contracts -q` | 901 passed across 152 results, 0 failed, 0 ignored |
| `cargo test -p goat2-host-peer -q` | 79 passed, 0 failed, 0 ignored |
| `cargo test -p goat2-host-ws -q` | 504 unit and 15 integration passed, 0 failed, 1 ignored benchmark |
| `cargo test -p goat2-client-ffi -q` | 82 passed, 0 failed, 0 ignored |
| `RUST_TEST_THREADS=1 cargo test -p goat2-host --test remote_board` | test result: ok. 9 passed; 0 failed; 0 ignored |
| `RUST_TEST_THREADS=1 cargo test -p goat2-host --test remote_board --test board_ws --test remote_memory --test admission --test phone_ws --no-fail-fast` | remote_board 9, board_ws 6, remote_memory 6, admission 24, phone_ws 24 passed, 0 failed, 0 ignored |
| `cargo clippy -p goat2-contracts -p goat2-host-peer -p goat2-host-ws -p goat2-host -p goat2-client-ffi --all-targets -- -D warnings` | Finished dev profile in 2m 48s, exit 0 |
| `cargo fmt --check`, `git diff --check`, `git diff c11c09cf49..HEAD --check -- crates` | exit 0 |

Disk preflight passed. The worktree target measured 22G by du after the
checks, above the 15G lane budget. No target cleanup by this task. Zero
debug bundles in target/debug/deps.

NOT RUN: `fanout_bench`, the explicitly ignored release benchmark
(`crates/goat2-host-ws/src/ws/fanout_tests.rs:352-353`).

NOT RUN: independent pre-merge review, live two-device UI, CI and cross-OS
validation. This local Rust lane used the two-host in-process harness.

## Lead integration and independent review (head a3f821e026)

Contract `c11c09cf49` was pinned by the lead before the Rust and client slices started; client and web
slices landed in `c83963b111` (red tests), `0297b28bad`, `3d6173af53`, `cfb429fbef`, `967a51ce2f`.
Fresh gate run on the combined head found one stale exact-match expectation: `apps/web/src/host/c52c.test.ts:110`
asserts the whole fake-host status frame, which now carries `remoteBoard: true`; `a3f821e026` adds the field.

| Command (lead, fresh) | Result |
| --- | --- |
| `cargo fmt --all --check`; clippy on goat2-contracts, goat2-host-peer, goat2-host-ws, goat2-client-ffi, goat2-host `--all-targets -D warnings` | exit 0, exit 0 |
| `cargo test -p goat2-contracts -p goat2-host-peer -p goat2-host-ws -p goat2-client-ffi --no-fail-fast` | 1581 passed, 0 failed, 1 ignored (fanout_bench) |
| `RUST_TEST_THREADS=2 cargo test -p goat2-host --test remote_board --test board_ws --test remote_memory --test admission --test phone_ws --test board_mcp` | 9 / 6 / 6 / 24 / 24 / 9 passed, 0 failed |
| `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm check:parity`, `node scripts/check-discipline.ts e75a058c83 HEAD`, `git diff --check` | all exit 0 |
| `pnpm -C apps/web test` (full unit) | 9128 passed, 1 skipped, 0 failed |
| `pnpm -C apps/web test:browser RemoteDescendantOpen.browser.test src/board/` | 11 passed |
| `pnpm -C packages/goat2-client test` / `pnpm -C packages/client-runtime test` | 2552 / 5041 passed, 0 failed |
| `pnpm -C apps/desktop test` / `pnpm -C apps/mobile test` | 1999 passed, 8 skipped / 11691 passed, 1 skipped, 0 failed |

Before/After capture: fake host `/?fake=remote-project-scripts` (thread "Update onboarding copy" on Studio Mac).
Base `e75a058c83`: `/board` answers "No command or skill matching" and the right panel lists no Board.
Head: `/board` is offered, the panel toggle carries the needs-you count and the Board tab shows Studio Mac's board.

Independent review (Astra 6.3 high, read-only, `e75a058c83..d5abe113a4`): **0 P0 / 0 P1**. Fix-forward items:

* P2: a frame naming this host explicitly is served locally without `machine` on its `board_update`, while
  clients key the watch by the supplied node (`crates/goat2-host-ws/src/ws/remote_board.rs:240-245`,
  `packages/goat2-client/src/hostClient/watches.ts:180`, `packages/client-runtime/src/goat2/wire.ts:794`).
  Clients send `machine` only for threads on other machines, so this needs a client that names itself.
* P2: pending request ids are checked per target only (`remote_board.rs:243-266`); a client reusing a
  `reqId` across machines gets competing replies. Reserve ids per connection.
* P2: the owner's panel stream reply queue is unbounded while board slots free before replies drain
  (`crates/goat2-host-ws/src/ws/peer/panel_stream.rs:27`, `crates/goat2-host-ws/src/ws/board.rs:410-411`).
* P2: drain waits and queued requests in `remote_board.rs:403-429` have no deadline.
* P3: `apps/mobile/src/features/board/useMobileBoard.test.tsx:253-263` uses a node id the machine-ref decoder
  would refuse.
* GOAT 1 (`origin/dev` `apps/web/src/rightPanelStore.ts:22-33`) has no Board; nothing to port.

Known limits: the web hides force-stop for members of a remote board (`orchestration_change` has no
machine target); the pop-out thread window has no right panel, so no board there.

NOT RUN: live two-machine UI over a real Pen link, Windows/Linux host run, CI opt-in jobs (no labels per
lane brief), `fanout_bench`.
