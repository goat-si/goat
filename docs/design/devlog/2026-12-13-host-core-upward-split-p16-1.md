# `goat2-host-core` Upward Structural Split (`P16-1`)

## Goal
Reduce `crates/goat2-host-core/src` production line count from `119,794` (`119,810` ceiling) to `<= 92,000` prod LOC via clean, incremental upward extractions with zero behavior change, zero new `goat2-host-core` dependencies (`host-core-internal-deps <= 35`), and lower `host-core-src-lines` ratchets in `scripts/ratchets.json` with each landed wave.

## Baseline & Audit Evidence
- Baseline commit: `3981a027f9` (`origin/goat2`, 2026-12-13).
- Observed via `pnpm check:ratchets` on `3981a027f9`:
  - `host-core-src-lines`: `119794 / 119810`
  - `host-core-internal-deps`: `35 / 35`
  - `host-core-inner-fields`: `60 / 61`
  - `host-core-inner-locks`: `28 / 29`
  - `goat2-host-src-lines`: `14354 / 14355`
  - `crates-without-layer`: `0 / 0`
  - `crate-layer-violations`: `0 / 0`
- Observed directory sizes (non-test `.rs` lines in `crates/goat2-host-core/src/`):
  - `ws/`: ~2,933 L (`remote_panel`, `remote_projects`, `remote_settings`, `remote_storage`)
  - `channels/slack_runtime*`: ~2,075+ L
  - `scheduled_tasks/`: ~2,584 L (`runner.rs`, `runner/*`, `gate.rs`, `quiet.rs`)
  - `appearance/`: ~1,596 L (`store.rs`, `client_patch.rs`, `sanitizer.rs`, `mcp.rs`)
  - `dev_import.rs`: ~1,200 L
  - Wave C2 candidates: `control/` (~7,672 L), `worktree/` (~5,489 L), `thread_actions/` (~4,116 L)

## Decisions
1. **Wave C1.1 (`appearance/`)**: Move `store.rs`, `client_patch.rs`, `sanitizer.rs` (no `Host` dependency) into existing L2 `goat2-host-assets::appearance`, re-export from `goat2-host-core::appearance`. Move `appearance/mcp.rs` (only called by `goat2-host-mcp-dispatch`) into existing L7 `goat2-host-mcp-dispatch::appearance::mcp`. Zero new crates or runtime hooks.
2. **Wave C1.2 (`dev_import.rs`)**: Move `dev_import.rs` upward into L6 `goat2-host-import` behind a `DevImportRuntime` hook in `goat2-host-core`, installed by `goat2-host`.
3. **Wave C1.3 (`ws/`)**: Bump `goat2-host-ws` from L5 to L6 (only `goat2-host` L8 depends on it) so it can depend on `goat2-host-core`, and move `ws/remote_{panel,projects,settings,storage}` upward behind a `WsRemoteRuntime` hook in `goat2-host-core`. Pure frame helpers stay in `goat2-host-peer` / `goat2-host-ports`.
4. **Wave C1.4 (`scheduled_tasks/`)**: Move `scheduled_tasks/{runner*,quiet.rs}` upward into L6 `goat2-host-scheduler` behind a `SchedulerRuntime` / `SchedulerPort` seam, and move `scheduled_tasks/gate.rs` (called only from `goat2-host-mcp-dispatch`) into L7 `goat2-host-mcp-dispatch`.
5. **Wave C1.5 (`channels/slack_runtime/`)**: Move `channels/slack_runtime*` upward into L6 `goat2-host-slack` behind a `SlackChannelRuntime` hook in `goat2-host-core`.

## Active Branches/SHAs
| Branch | Scope | Tip or landed SHA (date) |
|---|---|---|
| `goat/cf70eac8` | Wave C1 (`appearance`, `dev_import`, `ws`, `scheduled_tasks`, `slack_runtime`) | in progress (base `3981a027f9`, 2026-12-13) |

## Verification Proofs
- Baseline `pnpm check:ratchets` on `3981a027f9`: PASS (`host-core-src-lines: 119794 / 119810`).
- Wave C1 verification: pending.
- NOT RUN: full workspace clippy, `pnpm -r typecheck`, `check-discipline`, and Wave C2 checks (pending implementation).

## Open Gaps
- Complete Wave C1 slices, lower `host-core-src-lines` ceiling, run full local verification + independent review, open Wave C1 PR (Fast CI only, `merge=false`).
- Execute Wave C2 (`control/`, `worktree/`, `thread_actions/`, `Inner` sub-struct grouping) to reach `<= 92,000` prod LOC.
