# Host Remote Peer RPC Wrapper Deduplication

## Goal

Deduplicate remote-machine peer RPC handshake, capability check, caller-brain-stamp, bounded WebSocket write/close, and timeout boilerplate across `crates/goat2-host-mcp-dispatch` and `crates/goat2-host-ws/src/ws/`, preserving C4 fence ordering and idempotency invariants while making new remote RPC endpoints plug in without copy-pasting fence bugs.

## Baseline & Audit Evidence

- Baseline commit: `51d05d16507594844e6505b38eb311d204bf5b93` (`origin/goat2`, 2026-12-29).
- Observed audit across the target files before changes:
  - `crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch/`: 7 modules (`remote_read.rs`, `remote_queue.rs`, `remote_diagnostics.rs`, `remote_task_cancel.rs`, `remote_control.rs`, `origin_report.rs`, `artifact_transfer_caller.rs`) repeated `verify_caller_active`, `remote_send_ceiling`, `open_and_handshake_peer_rpc`, `supports_*` + `remote_outdated`, `recheck_caller`, `caller_brain_stamp`, `client.stamp`, and 500ms `client.socket.close(None)` teardown.
  - `crates/goat2-host-ws/src/ws/`: `remote_app.rs`, `remote_artifacts.rs`, `remote_board.rs`, and `remote_thread.rs` each duplicated bounded `socket.send(...)`, JSON `pong` replies, and 500ms `socket.close(None)` teardown (`remote_artifacts.rs` also had an unbounded `socket.send(Message::Pong(data))`); `ws/peer/rpc.rs` repeated `not_allowed` response serialization, 3-capability admission predicates, and simple RPC audit logging.

## Decisions

1. **Extension trait for `PeerRpcClient::close_bounded` (`crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch.rs`)**: `PeerRpcClient` is defined in `goat2-host-peer` (outside write scope), so `PeerRpcClientExt::close_bounded` is defined in `remote_dispatch.rs` (500ms timeout) and imported across all 7 submodules.
2. **Composable C4 peer RPC helpers (`crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch.rs`)**:
   - `open_capable_peer_rpc`: opens and handshakes `/mesh/rpc`, checks peer capability predicate, and closes boundedly before returning `remote_outdated` unsent.
   - `stamp_peer_rpc` / `stamp_peer_rpc_releasing` (`PeerRpcAuth::{Read, WriteUnmoded, WriteMode}`): runs post-handshake `recheck_caller` (for moded writes) and `caller_brain_stamp`; on any refusal (`recheck_caller`, `caller_brain_stamp`, or `brain_fence_unsupported`), **drops `capability_fence` before awaiting any socket close I/O** so a stalled peer transport never extends the send fence across errors (fixed in Round 1 review, P1-1, covered by `wrapper_tests::stamp_peer_rpc_releasing_drops_capability_fence_before_close_io`).
   - `dispatch_stamped_peer_rpc` and `dispatch_moded_peer_rpc` (`PeerRpcMode`, `StampedPeerRpcOutcome::{NotSent, Sent}`): enforce exact C4 order (`verify_caller_active` before network I/O -> ceiling/optional Plan check -> `open_capable_peer_rpc` -> `prepare` for optional capability fence -> `stamp_peer_rpc_releasing` immediately before `send_peer_rpc_releasing`), separating pre-send refusals (`NotSent`) from post-send transport failures (`Sent(Err)` -> `unknown_outcome` / `outcome_unknown` idempotency hold) with zero `unreachable!` / `.expect()`.
   - `thread_send_remote`, `thread_wait_remote`, `stop_remote`, `origin_report`, and `artifact_transfer_caller` compose `open_capable_peer_rpc`, `stamp_peer_rpc`, and `close_bounded` to preserve attachment streaming, wait promotion, and `STOP_ANY` conditional recheck semantics verbatim.
3. **Intentional security-tightening behavior deltas (recorded per Round 1 review P2-2)**:
   - `host_diagnostics_remote` (`remote_diagnostics.rs`) now runs `verify_caller_active` before dialing via `dispatch_stamped_peer_rpc`, refusing ended runs (`no_active_run`) and fenced-out Pool bots (`brain_fenced`) before network I/O (matching `thread_read_remote`, `thread_wait_remote`, and `caller_op_remote`; covered by `remote_diagnostics::tests::host_diagnostics_remote_refuses_ended_run_before_dialing`).
   - `artifact_transfer_caller::push_inner` now computes `caller_brain_stamp` after `artifacts_client` handshake via `stamp_peer_rpc` (immediately before reserve/send) and closes the socket boundedly on pre-send refusal.
4. **Shared bounded WS helpers (`crates/goat2-host-ws/src/ws/peer/rpc.rs`, re-exported via `ws/peer/mod.rs`)**:
   - Added generic `write_peer_frame_bounded` plus `write_peer_text_bounded`, `write_peer_pong_bounded`, and `close_peer_socket_bounded` in `crates/goat2-host-ws/src/ws/peer/rpc.rs`.
   - Added a 1-statement `pub(crate) use rpc::{...};` re-export in `crates/goat2-host-ws/src/ws/peer/mod.rs` (required by Rust visibility because `mod rpc;` is private inside `ws::peer`).
   - Migrated `remote_app.rs` (capability check + bounded close moved outside `timeout_at(open_until)` so `Outdated` cannot become `Unreachable`, P3-1), `remote_artifacts.rs` (errors emitted before bounded close on every exit path, P3-2), `remote_board.rs`, `remote_thread.rs` (errors emitted before bounded close on `remote_outdated`, P3-2; `#[cfg(test)] use futures_util::SinkExt;` kept in `remote_thread.rs` because sibling test files are outside write scope), and `ws/peer/rpc.rs`'s writer task.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `feat/host-remote-peer-rpc-wrapper-dedup` | remote-peer-rpc-dedup lane | `goat2-host-mcp-dispatch` (`remote_dispatch.rs`, 7 submodules), `goat2-host-ws` (`ws/peer/{mod,rpc}.rs`, `ws/remote_{app,artifacts,board,thread}.rs`), devlog | Round 1: `1b847ad192`, Round 2 (code): `674c316a8f` (2026-12-29) |

## Verification Proofs

Observed on code commit `674c316a8f4c5f3fb2065d62fccc7a89c709c412` (re-verified independently by Round 2 reviewer using built binaries with `TMPDIR=/private/tmp`):
- `scripts/disk-preflight.sh` -> exit 0, kache 2.4.0 healthy.
- `cargo fmt --all -- --check` -> exit 0.
- `cargo clippy --locked --all-targets -p goat2-host-mcp-dispatch -p goat2-host-ws -- -D warnings` -> exit 0, 0 warnings.
- `python3 scripts/check-layers.py --manifests` -> exit 0 (`80 crates, 0 without a layer, 0 layer violations`).
- `pnpm check:ratchets` -> exit 0, all ratchets passing (`rust-production-unwrap-expect` lowered 1224 -> 1222).
- `node scripts/check-discipline.ts 51d05d16507594844e6505b38eb311d204bf5b93 HEAD` -> `0 finding(s)`.
- `TMPDIR=/tmp cargo test --locked -p goat2-host-mcp-dispatch -- wrapper_tests host_diagnostics_remote_refuses_ended_run_before_dialing` -> 2 passed, 0 failed.
- `TMPDIR=/private/tmp RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-mcp-dispatch -- mcp::remote_dispatch` -> 87 passed, 0 failed.
- `TMPDIR=/tmp RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-ws` -> 832/833 lib passed + rerun of `connectors_http::import_tests::an_import_needs_the_owner_on_this_machine_and_a_small_file` passed (1/1) + 17/17 integration tests passed (plus Round 2 reviewer ran `goat2-host-ws ws::`: 627 passed, 0 failed, 1 ignored).
- End-to-end `crates/goat2-host/tests/` suites (`TMPDIR=/private/tmp RUST_TEST_THREADS=4`):
  - `artifacts_ws`: 10/10 passed.
  - `remote_app_pen2`: 5/5 passed.
  - `remote_board`: 11/11 passed.
  - `remote_dispatch_pen2`: 152/152 passed in one run (`TMPDIR=/private/tmp`).
  - `remote_thread_view`: 103/103 passed.
- Replacement check (`rg`):
  - `open_and_handshake_peer_rpc|socket\.close\(None\)` across the 7 `remote_dispatch` modules -> 0 matches.
  - `socket\.send\(|socket\.close\(` across `remote_{app,artifacts,board,thread}.rs` -> 0 matches.
- `.dSYM` count in `target/debug/deps/` -> 0.
- Forbidden scope check (`crates/goat2-host-core/src`, `mcp/environment.rs`, `goat2-host-ws/src/lib.rs`, `*_http.rs`) -> 0 files touched.
- Modified prod `.rs` line count max -> 936 lines (`remote_thread.rs`, all <= 1,000 lines).
- `NOT RUN:` full `cargo test --locked -p goat2-host-mcp-dispatch` rerun after Round 1 fixes (ran on `1b847ad192` with 974/975 lib + 2/2 integration passing; `mcp::thread_groups::tests::force_stop_answers_when_the_engine_never_stops` failed on `1b847ad192` and was not checked on base `51d05d16507594844e6505b38eb311d204bf5b93`; all 87 `mcp::remote_dispatch` unit tests + 152 `remote_dispatch_pen2` integration tests passed on `674c316a8f`); other `crates/goat2-host/tests/` binaries outside the 5 remote suites above; full workspace `cargo test --workspace`.

## Cross-Model Review Log

- **Round 1 (`codex` / `anthropic/claude-opus-5-6`, `high`, `full-access`, on `1b847ad192`)**: `REQUEST_CHANGES` — P0: 0, P1: 1, P2: 2, P3: 7.
  - Fixed P1-1 (`stamp_peer_rpc_releasing` drops `capability_fence` before any close I/O + stalled-transport regression test).
  - Fixed P2-1 (ran all 5 `goat2-host` Pen 2 integration test suites and added explicit `NOT RUN:` lines).
  - Fixed P2-2 (documented `host_diagnostics_remote` + `push_inner` behavior deltas and added `host_diagnostics_remote_refuses_ended_run_before_dialing`).
  - Fixed P3-1 (`remote_app.rs` close outside `open_until`), P3-2 (`remote_artifacts.rs` and `remote_thread.rs` emit errors before bounded close), P3-3 (`remote_control.rs` bounded close on `replyTo`/`carry_agent_files` refusals), P3-4 (removed unused client arg, `unreachable!`, and `.expect()` via `dispatch_moded_peer_rpc`), P3-7 (devlog updated).
- **Round 2 (`codex` / `anthropic/claude-opus-5-6`, `high`, `full-access`, on `674c316a8f`)**: `APPROVE` — P0: 0, P1: 0, P2: 0, P3: 4 (all fix-forward).

## Open Gaps

- Fix-forward P3 follow-ups:
  - Unify `dispatch_moded_peer_rpc` and `dispatch_stamped_peer_rpc` so the verify/ceiling/open/prepare sequence lives in one function (removes the `WriteModed` without captured mode arm too).
  - Extend `wrapper_tests` to also cover `caller_brain_stamp` and `brain_fence_unsupported` fence-drop-before-close branches directly.
  - Out of write scope: migrate 5 hand-written 500ms `client.socket.close(None)` calls in `crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch/remote_launch.rs` (R1 P3-5).
  - Out of write scope: move `use futures_util::SinkExt;` from `#[cfg(test)]` in `remote_thread.rs` into `remote_thread_spare_tests.rs` and `remote_thread_suggestion_tests.rs` (R1 P3-6).
- Stage 1 Batch/Train policy: push `feat/host-remote-peer-rpc-wrapper-dedup` and open PR against `goat2` (do not merge; `[GOAT2GOAT]` will batch-merge via `ci:train` once Stage 1 Fast CI is green).
