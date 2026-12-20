# P1 Protocol & Terminal Compatibility Upgrades (`rmcp` MCP Tasks + Windows ConPTY DEC `9001` & `herdr-core 0.1.23`)

- **Branch:** `feat/ade-rmcp-tasks-and-conpty-dec9001`
- **Base:** `origin/goat2` (`a468adbc3d`)
- **Work Class:** C4 (MCP auth/scoping boundary, terminal input framing, external runtime SHA-256 pin sync)
- **Implementation Commits:**
  - `e398b02e79` — `feat(mcp): wire rmcp 3.16.0 MCP Tasks protocol (tasks/get, list, cancel, result, update)`
  - `d17c578b33` — `feat(terminal): preserve Windows ConPTY DEC 9001 ordering and bump herdr-core pin to 0.1.23`

## 1. 4-Layer Vertical Wiring Summary

| Slice | Layer 1 (Protocol / Transport) | Layer 2 (Auth / Framing / Bounds) | Layer 3 (Host / Service State) | Layer 4 (Runtime Pin / Tests) |
|---|---|---|---|---|
| **Slice 1 — `rmcp 3.16.0` MCP Tasks Protocol** | `crates/goat2-host-mcp/src/mcp/server_handler.rs`: advertises `.enable_tasks()` (`io.modelcontextprotocol/tasks`), implements `get_task`, `update_task`, `cancel_task`, and `on_custom_request` routing for `tasks/list` and `tasks/result` (unrecognized methods still return `-32601`). | `crates/goat2-host-mcp/src/mcp/tasks_protocol.rs`: enforces client tasks capability (`-32021`), strictly thread-scoped grants (rejects outside client tokens fail-closed), dual Plan-mode detectors (`is_plan_mode` + `caller_in_plan_mode`), `brain_fence` + `CALL_BRAIN_DEADLINE` + `call_busy`, bounded IDs/cursors/limits (`1..=50`), opaque `-32602 "Unknown task"` for both unknown and foreign tasks (zero existence oracle), fail-closed `NeedsHuman` mapping, and triple redaction (`redact_untrusted_value`, client tokens, remote tokens) with raw transcript lines omitted. | `crates/goat2-host-api/src/api/mcp_args.rs` (`TaskListArgs`), `crates/goat2-host-ports/src/api.rs` (default `McpHost::task_list`, keeping `crates/goat2-host` facade `+0L`), `crates/goat2-host-mcp-dispatch/src/core/mcp_ops.rs` + `decisions_tasks.rs` (`mcp_task_list` explicitly refusing outside clients and filtering strictly via `is_owned_child_or_launch`, deterministic `(updated_at DESC, id ASC)` cursor paging). | Full HTTP JSON-RPC tests in `crates/goat2-host-mcp/src/mcp/tests/tasks_protocol.rs` and real-host Layer 3 scoping tests in `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/task_list_scoping_tests.rs`. |
| **Slice 2 — Windows ConPTY DEC `9001` & `HC_PINNED_VERSION` `0.1.23`** | `crates/goat2-host-ports/src/terminal/ws.rs` (`ws/output.rs` untouched `+0L`): `run_input` partitions `Input::Write` into exact FIFO `AutomaticDec9001Response` and `UserData` segments, delivering lease-exempt DEC `9001` DECRPM responses even if preceding `UserData` hits `NotLeaseHolder`. | `crates/goat2-host-terminal/src/terminal/conpty_dec9001.rs`: UTF-8 continuation-safe (`せ`/`┛`/`갛` `0x9B` safe, UTF-8 C1 `0xC2 0x9B` aware) VT500 streaming `Dec9001Tracker` (`?9001h`, `?9001l`, compound modes, DECRQM `?9001$p`, bounded param/intermediate buffers, `IgnoreCsi`, `CAN`/`SUB`/`ESC` abort), lossless `partition_dec9001_input_segments`, and $O(N)$ `split_input_preserving_sequences` preventing mid-CSI or mid-UTF-8 frame splits. | `crates/goat2-host-terminal/src/terminal/service.rs`, `service/attach.rs`, `service/io.rs`, `client.rs`: leaf-locked `PaneControl::dec9001`, reset on attach, fed in `pump`; `write_automatic_input` serialized on the shared `input_order` lock with revocation guard and `frame::AUTOMATIC_INPUT` / `frame::DATA` fallback; sequence-safe chunking in `write_unleased`, `write_automatic_input`, and `send_input_guarded`. | `HC_PINNED_VERSION` bumped `0.1.22` -> `0.1.23` in `crates/goat2-host-terminal/src/terminal/mod.rs` and synced with verified official `https://releases.herdr.dev/core/0.1.23/manifest.json` SHA-256 pins across `scripts/release/release-types.ts` (999L, `+0` net lines), `scripts/build-dev-app.sh`, `verify-release-artifacts.test.ts`, and `verify-mac-compile-cache.test.ts`. |

## 2. Independent Phase A Audit Adjustments Folded In

Independent Neon Phase A audit (`thr_6fb25fbf8c6f71d9bcfe46d8d26535aa`, `gemini-4-neon`, high reasoning) flagged 1 P0 and 7 P1 items, all resolved before implementation:
1. **P0 — UTF-8 multibyte tracking for `0x9B`:** Added `utf8_remaining` + `ParserState::Utf8C2` + `utf8_char_step` across tracker, partitioner, and chunker with regression tests for `せ?9001;2$y`, `┛?9001h`, `갛?9001l`, `›?9001$p`, and `"\u{009b}?9001;2$y"`.
2. **P1 — Dual Plan detectors & brain deadline:** Wired both `is_plan_mode` and `caller_in_plan_mode`, `brain_fence`, `CALL_BRAIN_DEADLINE`, and `call_busy` in `tasks_protocol.rs`.
3. **P1 — Layer 3 outside-client defense in depth:** `mcp_task_list` explicitly rejects `outside_client_for_caller` and filters directly via `is_owned_child_or_launch`.
4. **P1 — `NeedsHuman`, `tasks/update` oracle, & `ThreadStatus` mapping:** Mapped `NeedsHuman` to fail-closed `-32600`, `tasks/update` to uniform `-32602` without probing existence, `NeedsYou` to `TaskStatus::Working`, and hardcoded `host: None`.
5. **P1 — Stateless HTTP compatibility (`NeverSessionManager`):** Verified all 5 `tasks/*` methods over HTTP with and without inline `_meta["io.modelcontextprotocol/clientCapabilities"]` (`-32021`) and strict cursor validation.
6. **P1 — VT500 `IgnoreCsi` & chunker invariants:** Guaranteed `1..=max_chunk.max(1)` bounds, `max_chunk == 0` safety, `IgnoreCsi` overflow state, and `CAN`/`SUB`/`ESC` abort.
7. **P1 — Revocation guard & mixed-segment error handling:** Enforced `!attached.revoked` per frame in `write_automatic_input`, awaited `sent_rx` under `input_order`, and continued delivering lease-exempt DEC `9001` DECRPM segments after `NotLeaseHolder` on `UserData`.
8. **P1 — Ratchet ceilings & full 4-target `0.1.23` SHA-256 sync:** Kept `scripts/release/release-types.ts` at 999 lines (`+0`), `service.rs` at 962 lines, `crates/goat2-host/` at `+0L`, `ws/output.rs` at `+0L`, zero production `.unwrap()`/`.expect()`, and synced all 4 target hashes from `0.1.23/manifest.json`.

## 3. Verification Proofs (RED -> GREEN & Gates)

- **Slice 1 RED -> GREEN:**
  - Baseline RED: `cargo test --locked -p goat2-host-mcp --lib tasks_protocol` failed (`server must advertise io.modelcontextprotocol/tasks capability`).
  - Post-fix GREEN: `cargo test --locked -p goat2-host-mcp --lib tasks_protocol` (`3 passed; 0 failed`), `read_resource` (`1 passed; 0 failed`), `cargo test --locked -p goat2-host-mcp-dispatch --lib task_list_scoping_tests` (`1 passed; 0 failed`).
- **Slice 2 RED -> GREEN:**
  - Baseline RED: `cargo test --locked -p goat2-host-terminal --lib writer_guard_tests` failed (`left: "0.1.22", right: "0.1.23"`).
  - Post-fix GREEN: `cargo test --locked -p goat2-host-terminal --lib conpty_dec9001` (`5 passed; 0 failed`), `writer_guard_tests` (`15 passed; 0 failed`), `cargo test --locked -p goat2-host-ports --lib terminal::ws::tests::protocol` (`6 passed; 0 failed`).
  - Release pin sync: `assertHcPinMatchesHost` OK, `node --test scripts/release/fetch-server-runtime.test.ts` (`3 passed; 0 failed`), `verify-release-artifacts.test.ts` + `verify-mac-compile-cache.test.ts` (`12 passed; 1 failed` solely due to host Node < 26 lacking OpenSSL 3.5 `ml-dsa-65`).
- **Workspace Gates:**
  - `cargo fmt --all --check`: PASS
  - `cargo clippy --locked -p goat2-host-api -p goat2-host-ports -p goat2-host-mcp -p goat2-host-mcp-dispatch -p goat2-host-terminal --all-targets -- -D warnings`: PASS (`0` warnings)
  - `pnpm check:ratchets`: PASS (`0` violations; `rust-file-lines-over-1000: 133/134`, `file-lines-over-1000: 0/0`, `rust-production-unwrap-expect: 1902/1943`)
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (`discipline: 0 finding(s)`)
- **Independent Neon C-Gate Review (`thr_192228f1bde9f9fb544267925a22e4d4`, `gemini-4-neon`, high reasoning):**
  - Verdict: **PASS** (`0` P0, `0` P1; 2 minor non-blocking P2 fix-forward observations noted for malformed high-byte-after-ESC recovery and pre-trim `taskId` length check).

## 4. Explicit `NOT RUN:` List

- `NOT RUN:` Whole-workspace / 10k-test sweeps (per focused-local-tests directive).
- `NOT RUN:` Live Windows ConPTY end-to-end execution (Linux build host; verified via VT500/UTF-8 parser/splitter unit tests, `FakeCore` FIFO/lease integration tests, and verified Windows `herdr-core-windows-x86_64.zip` `0.1.23` layout + SHA-256).
- `NOT RUN:` `assembleReleaseArtifacts` `ml-dsa-65` keygen subtest in `scripts/release/verify-release-artifacts.test.ts` (requires Node 26 / OpenSSL 3.5 runtime).
