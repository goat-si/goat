# 2026-12-20 — Fix Hub `IdleCheck` Dirty Livelock (#6828) & Non-Hub `CreateBot` Hub Routing (#6827)

- **Branch**: `fix/hub-idlecheck-dirty-and-create-bot-forwarding`
- **Base (`origin/goat2`)**: `829cc85f6f3b391fb3d05bb7e280c85ac1f9bc6d`
- **Classification**: C4 (Hub write admission/replication fence, roster edit clean gate, Pen mesh WS forwarding & paired-phone security boundary, Web/Mobile UI bot creation authority)

## Root Causes

1. **#6828 (`Msg::IdleCheck` Hub dirty livelock + synchronous `view.clean()` rejection)**:
   - `Writes::enter()` (`crates/goat2-host-core/src/core/actor/bot_write.rs`) unconditionally called `begin_bot_write()` on every mailbox message for a bot conversation, including periodic no-op `Msg::IdleCheck` ticks (firing every 30s during Antigravity's 5-minute focused idle-reclaim window plus 60s actor eviction).
   - Each `begin_bot_write()` committed a new `HubCommand::Dirty` and bumped `hub.revision`, aborting in-flight Hub archive replication (`send_copy()`) and causing a ~2.5s `replace_receivers` restart loop until all idle checks ceased.
   - `roster::enter()` (`crates/goat2-host-core/src/bot/commands/roster.rs`) rejected `CreateBot` immediately with `Reason::BrainFenced` whenever `hub.dirty.is_some()` or background replication held the shared `roster` read lock, with no bounded flush/drain.

2. **#6827 (Non-Hub `CreateBot` failure + local UI defaults)**:
   - On non-Hub peers in an Auto-Hub fleet, `NewBotDialog` (`apps/web/src/bot-home/NewBot.tsx`), `Settings > Bots & Channels` (`apps/web/src/settings/settingsScope.tsx`), and mobile `useBotCreationMachine` (`apps/mobile/src/features/goat-bot/useBotCreationMachine.tsx`) defaulted to the local machine (`defaultExecutionMachine: "last"` / `defaultLocalScope`) instead of the elected Fleet Hub owner.
   - `remote_settings::handle_ui_frame` (`crates/goat2-host-ws/src/ws/remote_settings.rs`) only forwarded `ClientFrame::CreateBot` when `machine` was `Some(...)`, letting unaddressed `CreateBot { machine: None }` fall through to local `roster::admit()` and fail with `Reason::BrainFenced`.

## 4-Layer Vertical Wiring

| Layer | #6828 | #6827 |
|---|---|---|
| **1. Core / Host-WS** | `Writes::enter` (`bot_write.rs`) bypasses `begin_bot_write` and marks `entry.read_only = true` for no-op `Msg::IdleCheck` (unless `Phase::Idle` with `deferred_bot_switch.is_some()` or a due stranded queue head). `spawn.rs` gates `recover_mailbox` on `!mutation.read_only` and passes `idle_read_only` to `handle_permits.rs` (closing any TOCTOU window). `roster::enter_clean` (`crates/goat2-host-mesh/src/control_plane/roster.rs`, called from `crates/goat2-host-core/src/bot/commands/roster.rs`) performs a bounded (10s) flush/wait for transient Hub copies/dirty revisions while failing fast on non-Hub, non-leader, solo/unprotected empty-replica dirty revisions, or non-transient errors. | `remote_settings::handle_ui_frame` (`crates/goat2-host-ws/src/ws/remote_settings.rs`) auto-forwards unaddressed `ClientFrame::CreateBot { machine: None, .. }` to the ready remote Hub (`remote_owner` + fleet display name) strictly when `local_ui == true` (preserving `phone_policy.rs:179` 1-hop boundary and never redirecting explicit `machine: Some(local)`). |
| **2. Contracts** | Reuses `BotWrite`, `HubState`, `Reason::BrainFenced` with no wire schema breaks. | Reuses `HostStatus.poolOwner`, `HostStatus.poolMain`, `ClientFrame::CreateBot.machine`, `FleetSnapshot`. |
| **3. Web & Mobile UI** | `CreateBot` succeeds during/after idle ticks and bounded post-turn Hub seal. | Web `NewBot.tsx` reads `host_status` `poolOwner` via `createClientWatch` + `useSyncExternalStore` (0 new `useEffect`s, primitive snapshot), targets the remote Hub in Auto-Hub mode via `RemoteProvidersScope`, suppresses non-Hub picker / `"Use this machine"` fallbacks, and preserves `lastExecutionMachine`. Web `settingsScope.tsx` subscribes to `watchHostStatus` inside its existing `useEffect` and defaults `/settings/bots-channels` to the ready Auto-Hub owner when `selectedMachineId === null`. Mobile `mobileExecutionMachine.ts` (`resolvePoolBotCreationTarget`) + `useBotCreationMachine.tsx` default to the directly paired Hub owner, filter `direct` via `localBotCommandsAllowed`, and suppress non-Hub fallbacks in Auto-Hub mode. |
| **4. Defaults & Proof** | Fail-first unit (`bot_write_idle_tests.rs`) + 3-node Auto-Hub integration tests (`pool_tests.rs::auto_hub_6828_*`, `dirty_6212_last_replica_allows_ack_but_refuses_roster`). | Fail-first host-ws (`create_bot_hub_tests.rs`), Web (`NewBot.test.tsx`, `BotsChannelsRemote.test.tsx`), and Mobile (`mobileExecutionMachine.test.ts`) regression tests. |

## PABCD Audits

- **Pre-Build A-Gate (independent Neon auditor)**: Caught 1 P0 (mobile `MachineNotice` / `"Runs on"` picker still offering non-Hub secondaries) and 5 P1s (`IdleCheck` TOCTOU + `bot_write.rs` backoff test, solo/unprotected dirty spin + 30s RPC budget in `roster::enter`, explicit `machine: Some(local)` policy, Web `NewBot` non-Hub fallback suppression + test mock compatibility, `settingsScope` using `poolOwner` instead of `fleetSnapshot.home`). All resolved before/during Build.
- **Post-Build C-Gate (independent Neon auditor)**: **APPROVE** (0 P0, 0 P1; 1 P2 in `resolvePoolBotCreationTarget` distinguishing an explicit standalone primary entry from an absent entry — fixed and re-verified with `@goat/mobile` `tsc --noEmit`).

## Verification

- `cargo fmt --check`: PASS (0 diffs)
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo clippy --locked -p goat2-host-mesh -p goat2-host-core -p goat2-host-bot -p goat2-host-ws --all-targets -- -D warnings`: PASS (0 warnings)
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-core --lib bot_write`: PASS (18/18; red → green verified on `noop_idle_check_does_not_reserve_bot_write`)
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-core --lib auto_roster`: PASS (18/18)
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-bot --lib auto_hub_6828_`: PASS (2/2)
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-bot --lib dirty_6212_last_replica_allows_ack_but_refuses_roster`: PASS (1/1 in 0.82s)
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-ws --lib create_bot_hub_tests`: PASS (3/3; red → green verified)
- `pnpm --filter @goat2/web exec vitest run src/bot-home/NewBot.test.tsx src/settings/BotsChannelsRemote.test.tsx src/settings/SettingsScope.pages.test.tsx src/settings/SettingsRemoteParity.test.tsx`: PASS (4 files, 43/43; red → green verified)
- `pnpm --filter @goat2/web run typecheck`: PASS (0 errors)
- `pnpm --filter @goat/mobile run typecheck`: PASS (0 errors)
- `pnpm check:ratchets`: PASS (`host-core-src-lines: 91480 / 91495`, `rust-file-lines-over-1000: 134 / 134`, `react-effect-hooks: 139 / 139`, `react-effect-hooks-justified: 395 / 395`, `react-compiler-bailouts: 0 / 0`, `audit-unwired-seams`: 0 regressions)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: verified on committed HEAD

## NOT RUN

- `apps/mobile` `vp test run` (`mobileExecutionMachine.test.ts` execution): requires Node.js `26.12.1` + global `vp` CLI; host has Node.js `22.24.0` (`pnpm --filter @goat/mobile run typecheck` ran and passed cleanly).
- Full workspace `cargo test` across untouched crates (only targeted touched-crate suites were run per scope).
- Live desktop/mobile GUI visual click-through on a multi-node Auto-Hub fleet.
