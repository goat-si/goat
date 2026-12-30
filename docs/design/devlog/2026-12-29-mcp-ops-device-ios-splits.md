# Decompose `core/mcp_ops.rs`, `physical_ios/mod.rs`, and `physical_ios/stream_proxy.rs`

## Goal

Split three remaining production Rust monoliths (7,177 total lines) into cohesive submodules all at or below 1,000 lines, clearing 3 files from the `rust-file-lines-over-1000` ratchet while eliminating intra-module boilerplate duplication and preserving 100% of external imports, C4 security invariants, and static allowlists (`ENGINE_CWD_ALLOWLIST`, `vault_fence_starts.rs`).

## Baseline & Audit Evidence

- **Baseline commit:** `origin/goat2` @ `4bc33b8cce27ead7bef0936cb943c97cc210584e` (2026-12-29).
- **Observed monolith sizes (`wc -l`):**
  - `crates/goat2-host-mcp-dispatch/src/core/mcp_ops.rs`: 2,745 lines
  - `crates/goat2-host-device/src/physical_ios/mod.rs`: 2,383 lines
  - `crates/goat2-host-device/src/physical_ios/stream_proxy.rs`: 2,049 lines
  - Total: 7,177 lines
- **Allowlist & C4 audit (observed via `rg` and reading `scripts/lib/ratchets.ts`, `crates/goat2-host/tests/vault_fence_starts.rs`):**
  - `scripts/lib/ratchets.ts:724` (`ENGINE_CWD_ALLOWLIST`) pins `crates/goat2-host-mcp-dispatch/src/core/mcp_ops.rs` (`maxMatches: 1`) for `memory_remember`'s project-root fallback (`c.engine.cwd.as_str()`). Kept inside `core/mcp_ops.rs` as a lazy closure evaluated only after `authorize_memory_scope` succeeds.
  - `crates/goat2-host/tests/vault_fence_starts.rs:157-161` pins `physical_ios/native_daemon.rs` and `physical_ios/sidecar.rs` (untouched).
  - `scripts/secret-access.tsv:21` pins `core/mcp_ops/schedules.rs` (untouched).
  - Baseline `rust-file-lines-over-1000`: `117 / 118` (observed via `pnpm check:ratchets`).

## Decisions

1. **Preserve all root re-exports and `use super::*;` submodule imports (2026-12-29):**
   - `crates/goat2-host-mcp-dispatch/src/core/mcp_ops.rs` (2,745L -> 940L) keeps `impl McpHost for McpSurface` as a concise delegation surface plus `memory_remember`'s lazy `engine.cwd` closure, while extracting cohesive submodules:
     - `core/mcp_ops/guards.rs` (289L): shared auth/memory/history/project/attachment/remote-host/bot-proposal/code-run-snapshot guards and `render_permits`.
     - `core/mcp_ops/memory.rs` (149L): all 7 `memory.*` handlers unified through `authorize_memory_scope`.
     - `core/mcp_ops/bot_decisions.rs` (215L): brain fence/deadline, bot waits/notes/proposals/proactive updates, and `decision.answer` (`cap_*` human-only guard) / `decision.escalate`.
     - `core/mcp_ops/schedule_queries.rs` (97L): `schedule.list`, `schedule.delivery_list`, `schedule.test_filter`.
     - `core/mcp_ops/thread_control.rs` (327L): reply reads, mailbox close, thread list/stop/status/resend/organize-auth, queued-run start, and private-output carry helpers.
     - `core/mcp_ops/host_surface.rs` (471L): screen/channel/terminal/worktree/project/grant/html/attachment/code-mode/progress/`dispatch_extra` effects.
     - `core/mcp_ops/schedule_test_filter_tests.rs` (97L) and `core/mcp_ops/workspace_memory_tests.rs` (98L): moved inline `#[cfg(test)]` modules out of `mcp_ops.rs`.
   - `crates/goat2-host-device/src/physical_ios/mod.rs` (2,383L -> 387L) keeps `PhysicalIosService` struct, constructors, and private policy/revocation/control-guard helpers (`ControlGuard`, `verify_control_guard`, `ensure_control_epoch`, `paused_or_control_disabled`), re-exporting:
     - `physical_ios/error.rs` (351L): `PhysicalIosRecovery`, `PhysicalIosError`, `upstream_public_detail`.
     - `physical_ios/backend.rs` (256L): `ForegroundState`, `PairWifiResult`, `SidecarWsEndpoint`, `PhysicalScreenshot`, `InputSource`, `PhysicalIosBackend`.
     - `physical_ios/discovery.rs` (423L): discovery, USB control default, pairing/tailnet, screenshots, observation, apps/icons/AX.
     - `physical_ios/control.rs` (685L): leases, discrete actions, interactive 60Hz live touch (`lookup_active_live_touch`, `remove_matching_live_touch`), HID release.
     - `physical_ios/lifecycle.rs` (352L): pause/resume, control mode, stream/input channel opening, idle reclaim, shutdown.
   - `crates/goat2-host-device/src/physical_ios/stream_proxy.rs` (2,049L -> 342L) keeps public proxy state, `authenticate`, `query_param`, `ensure_enabled`, `recheck_principal_and_enabled`, error/CORS helpers, and `router`, extracting:
     - `physical_ios/stream_proxy/framing.rs` (241L): `PFWS`/`GHEV` framing, `StreamOutboundQueue`, upstream request builder, cancel-safe `any_revoked`.
     - `physical_ios/stream_proxy/handlers.rs` (769L): HTTP & WS dispatch (`handle_input_ticket`, `handle_agent_token`, `handle_ws_upgrade`, `handle_device_action`).
     - `physical_ios/stream_proxy/stream_ws.rs` (324L): cancel-safe video stream relay, keyframe-stall redial, `abort_writer`.
     - `physical_ios/stream_proxy/input_ws.rs` (190L): live-touch & discrete-action WebSocket loop with `biased;` revocation priority.
     - `physical_ios/stream_proxy/tests.rs` (455L): moved `stream_proxy_p0_tests`.
2. **Cross-Model Pre-PR C4 Review (2026-12-29):**
   - Independent read-only review on `c32a9b8d` returned **APPROVE** (0 P0, 0 P1, 0 P2, 4 P3).
   - Incorporated P3 #1 (`biased;` on outer revocation `select!` blocks in `input_ws.rs` and `stream_ws.rs`), P3 #2 (lazy closure for `memory_remember` default project key so `authorize_memory_scope` runs first), and P3 #3 (module-private visibility for internal helpers in `physical_ios/mod.rs`) in `0ceed78a`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/host-mcp-ops-and-device-ios-splits` | host monolith splits lane | `core/mcp_ops*`, `physical_ios/*`, devlog | `0ceed78a0ca5` + devlog commit (2026-12-29) |

## Verification Proofs

- `scripts/disk-preflight.sh` (observed on baseline): reported `239 GB free` (disk space OK), exited 1 in `dev-machine-check.sh` because the sandbox VM lacks `kache` and `libssl-dev` (lanes do not edit global machine config per AGENTS.md §7; crate builds use `rustls` cleanly).
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo clippy --locked --all-targets -p goat2-host-mcp-dispatch -p goat2-host-device -- -D warnings` on `0ceed78a` -> **PASS** (0 warnings).
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-device` on `0ceed78a` -> **PASS** (560 passed, 0 failed, 1 ignored).
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-mcp-dispatch` on `0ceed78a` -> 974 passed, 1 timing flake in untouched `mcp::provider_lifecycle::page_wait_tests::another_machines_page_is_not_opened_for_a_run_that_ended`; immediate rerun of that test passed (1 passed, 0 failed in 2.47s) and `tests/remote_mcp_keyed_write.rs` passed (2 passed, 0 failed). Earlier run on pre-P3 split passed 975/975 unit + 2/2 integration (0 failed).
- `cargo fmt --all -- --check` -> **PASS**.
- `pnpm check:ratchets` -> **PASS** (`rust-file-lines-over-1000`: `114 / 118`, down 3 from `117 / 118`; `raw-engine-cwd-reads`: `0 / 0`).
- `python3 scripts/check-layers.py --manifests` -> **PASS** (`ok, 80 crates, 0 without a layer, 0 layer violations`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> **PASS** (`discipline: 0 finding(s)`).
- Replacement check (`rg` across all 3 split trees) -> **PASS** (single definition per extracted helper, 0 duplicates).
- Scope & hygiene checks -> **PASS** (`0 .dSYM` bundles, `0` lines touched in `crates/goat2-host-core/src`, every modified/new production `.rs` <= 940 lines).
- **NOT RUN:** full workspace `cargo test --workspace` (scoped to the 2 changed crates per worktree rules; CI runs full workspace gate).

## Open Gaps

- **P3 (post-merge optional):** Move 5 short behavioral doc comments from the old `mcp_ops.rs` delegate methods onto the corresponding `mcp_*` implementations (noted as P3 #4 in C4 review; zero behavioral impact).
- **Stage 1 Batch/Train policy:** Branch pushed / PR opened against `goat2` (or verified git bundle attached on 403); waiting for coordinator batch train, **NOT merged**.
