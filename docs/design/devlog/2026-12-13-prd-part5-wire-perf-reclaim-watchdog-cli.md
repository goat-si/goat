# PRD Part 5: Wire Budget Lock, 6-Hook Perceived Perf Prewarm, Electron MessagePort RPC, V8 Idle Heap Reclaim, H-23 Low-Memory Watchdog & H-24 CLI Live WS Wait

## Goal

One Ready PR against `goat2` (merge freeze active: `merge = false`, `0` `ci:*` labels) delivering PRD Part 5 (`01-wire-budget-lock-and-perceived-perf` & `02-memory-reclaim-compile-cache-and-ademark-v2`) with `Unwired = Unshipped` vertical completeness:

1. **Wire Budget Lock (post-#5830):** Upgrade `crates/goat2-host-ws/tests/wire_budget` Ring B clients to negotiate `client_ws.zstd/1` (`dict:09b78446ef28d6cc`) while keeping `#13 thread-unfolded-legacy-client` uncompressed as the legacy baseline, verify lossless Z1 round-trip on live loopback WebSockets, and run `pnpm report:wire -- --tighten` to lock compressed ceilings in `scripts/metrics/wire/budgets.json` with a green `wire-budget` gate.
2. **6-Hook Perceived Performance Prewarm (Web):** Unify and wire 6 speculative prewarm hooks (`useFoldedTurnPrewarm`, `useRailDestinationPrewarm`, `useSidebarThreadPrewarm`, `useRightPanelTabPrewarm`, `useSettingsSectionPrewarm`, `useComposerAndPalettePrewarm`) obeying Save-Data / cellular / slow-link guards (`allowsSpeculativeLoad`), zero new React `useEffect` hooks, and zero new files under `apps/web/src/components/`.
3. **Electron `MessagePort` RPC Unification (Desktop + Web):** Transfer a dedicated `MessageChannelMain` `MessagePort` from main to trusted top-level app windows (`IPC_CHANNELS.RPC_PORT`), revoked on navigation/crash/close, unifying typed request/response, fire-and-forget notify, and topic push streams over one point-to-point channel with fallback to `ipcRenderer` before port attach, while keeping `main.ts <= 1000` lines, `preload.cts <= 1000` lines, and `bootBundle` under budget.
4. **V8 `idle_heap_reclaim` (Desktop Main + Renderer Coordination):** Event-armed (0 Hz at rest) main-process V8 idle heap reclaimer (`apps/desktop/src/runtime/idleHeapReclaim.ts`) using `v8.getHeapStatistics()` and a private V8 GC handle (never exposing `globalThis.gc`, never passing `--js-flags` / `--expose-gc`), with threshold gates, adaptive cooldown, kill switch `GOAT2_MAIN_IDLE_HEAP_RECLAIM=0`, and pressure-triggered immediate reclaim coordinated with renderer `idleMemoryReclaimWindow.ts`.
5. **`H-23` Low-Memory Watchdog (Rust Host + Electron Desktop + Web):**
   - Rust (`crates/goat2-host-kit/src/low_memory_watchdog.rs`): Immediate low-memory severity evaluation wired into `goat2_host_kit::pressure::Monitor::step_resources` (zero net lines in `crates/goat2-host-core/src/` and `crates/goat2-host/src/`), triggering bounded `heap::release_free_heap()` (`malloc_trim(0)` on glibc Linux), structured warning logs, and reclaim counters with cooldown hysteresis and `GOAT2_LOW_MEMORY_WATCHDOG=0` kill switch.
   - Desktop (`apps/desktop/src/runtime/lowMemoryWatchdog.ts`): Event-driven + bounded-check low-memory watchdog checking system free RAM and process RSS, invoking V8 `idle_heap_reclaim` + renderer `idleMemoryReclaim` + publishing `memory:watchdog` over `MessagePort` RPC so web triggers `noteIdleReclaimCandidate` (evicting Ghostty scrollback, syntax highlighter, diff workers).
6. **`H-24` CLI Live WS Wait (`crates/goat2-host-cli`):** `goat2 wait <thread_id>` / `goat2 thread wait <thread_id>` (`[--timeout <secs>] [--after-seq <n>] [--stream] [--json]`) subscribing live over verified loopback WebSocket (`subscribe_thread`) with zero HTTP polling, secret redaction, `--after-seq` monotonicity, SIGINT/SIGTERM clean unsubscribe, and semantic exit codes (`0` settled, `1` failed/timeout, `2` approval/human needed).

## Exclusions & Hard Invariants

- Do NOT touch `@goat2/motion` (owned by `thr_4dd7971d`).
- Do NOT touch git/SQLite reclaim (PR #5845) or macOS compile cache (PR #5847).
- `crates/goat2-host-core/src/` net production lines MUST be `<= 0` (ceiling `110,330`).
- `crates/goat2-host/src/` lines MUST stay `<= 14,355`.
- `apps/desktop/src/main.ts` and `apps/desktop/src/preload.cts` MUST stay `<= 1000` lines each.
- `apps/web/src` MUST add `0` new `useEffect` hooks, `0` new `useMemo`/`useCallback`, `0` new files under `apps/web/src/components/`, `0` React Compiler bailouts, `0` casts to `any` / non-null assertions.
- Public clean-room hygiene: zero competitor names, internal corpus paths, or private SPIs.

## Baseline & Audit Evidence

- Base: `origin/goat2` at `f5ffafa725` (2026-12-13).
- Disk preflight: 325 GB free on `lidge-AI-AI`, kache 2.4.0 healthy.
- Baseline `node scripts/metrics/wire/run.ts`: 31/31 scenarios pass, but all Ring B scenarios run uncompressed (`wire/decoded = 1.000`) because `wire_budget/host.rs` never negotiates `client_ws.zstd/1`.
- Baseline line counts: `apps/desktop/src/main.ts` = 996, `apps/desktop/src/preload.cts` = 1000, `crates/goat2-host/src` = 14355.
- Work Class: **C4** (Electron preload/MessagePort trust boundary, OS memory watchdog, authenticated CLI WebSocket client, wire budget ratchet).

## PABCD Log

- **P (Plan):** Documented above; Dual A-Gate reviews dispatched (`antigravity / gemini-4-neon`, `full-access`).
- **A (Audit):** Dual A-Gate completed (`thr_a3f1da38b75359c57d82b5257f31c210` A1: 2 P0, 5 P1; `thr_7096eec073f230d66deb9bb55239c89b` A2: 4 P0, 5 P1). **All 6 P0s and 10 P1s adopted into design before Build:**
  - Wire budget: Ring B negotiates `client_ws.zstd/1` + dict with exact live wire-vs-encode parity; `#13` stays legacy uncompressed; `#27` Ring C stays uncompressed; recalibrate pre-dict `floorRatio`s with `Wire-Budget-Raise:` waivers in commit + PR body.
  - `H-23` Rust: pure evaluation under `Monitor.inner` lock; `heap::release_free_heap()` + logging strictly after `drop(st)`; OS-exact signals (macOS kernel/swap only, Linux `memory_free_ratio`/PSI, Windows low-memory/commit/free); backward-clock-safe cooldown; no mutation of `MonitorState.non_disk` sustain levels; injectable config.
  - `H-24` CLI: `SubscribeThread { after: None, accept_batches: Some(true), fold_settled_turns: Some(false) }`, full replay state reconstruction, `ThreadReset::ThreadMissing -> thread_not_found`, race-free `--after-seq` requiring `RunFinished` at `seq > after_seq`, exit-2 filtering excluding `UsageLimit` and `Async`, full host-token + client-token redaction on `--stream` and final output, `execute_output` injectable writer, SIGINT/SIGTERM 500ms clean unsubscribe+close, ping/pong liveness.
  - Electron `MessagePort` RPC: top-level `ipcMain.on(IPC_CHANNELS.RPC_PORT)` pull handshake verified by `trustedInvoke`; wired for main windows + thread popouts; revoke on `did-start-navigation` (`isMainFrame && !isInPlace`), `did-navigate`, `render-process-gone`, `closed`, `destroyed`; closed `Map` allowlist; bounded in-flight requests; never expose raw `MessagePort` via `contextBridge`; guard `preload.cts` for 13 `node:vm` tests and keep `main.ts <= 1000`, `preload.cts <= 1000`; update `ipcChannels.test.ts`; negative test on `guestPreload.cts`; dispose on `will-quit`.
  - V8 `idle_heap_reclaim` + Desktop `H-23`: `try/finally` around `v8.setFlagsFromString`, lazy single-shot handle cache, zero `expose-gc`/`js-flags` text in `main.ts`; OS-accurate desktop memory checks (never raw `os.freemem()` on macOS or Linux); event-driven (zero unbounded timers); pressure-reclaim wired into `idleMemoryReclaimWindow.ts` and web `lib/idleMemoryReclaim.ts` `listen()` (0 new `useEffect`).
  - 6-Hook Web Prewarm: `L2-kit` modules strictly callback-based (zero `L3`/`L4` imports); keep `MessagesTimeline.tsx` untouched (preserving `rowsFilter.test.ts` SHA-256 pin); `mergeProps` / explicit handler+ref chaining on Rail, Sidebar, and Right Panel Tabs; `L4` route preloaders in `src/app/workspacePrewarm.ts`; guard `SettingsRouteContent` idle preload with `allowsSpeculativeLoad`; 0 new `useEffect`, 0 `useMemo`/`useCallback`, 0 files under `components/`.
- **B (Build):** All 6 slices implemented and committed with vertical wiring (`Unwired = Unshipped`):
  1. `281353e35d` — Wire budget lock post-#5830: Ring B negotiates `client_ws.zstd/1` (`dict:09b78446ef28d6cc`) with exact live Z1 decode + `encode_outbound` byte parity; `#13` legacy client and `#27` Ring C stay uncompressed; `pnpm report:wire -- --tighten` tightened 19 ceilings in `scripts/metrics/wire/budgets.json` and recalibrated 8 pre-dict `floorRatio`s with `Wire-Budget-Raise:` trailers.
  2. `f1814e46fa` — 6-hook perceived performance prewarm (`apps/web/src/lib/perceivedPerfPrewarm.ts`, `apps/web/src/hooks/usePerceivedPerfPrewarm.ts`, `apps/web/src/host/threadPrewarm.ts`, `apps/web/src/app/workspacePrewarm.ts`) wired across rail destinations, thread/bot sidebar rows, right-panel tabs, settings nav/routes (with `allowsSpeculativeLoad` guard), and composer/palette triggers; `MessagesTimeline.tsx` untouched (SHA-256 pin preserved); 0 new `useEffect`, 0 `useMemo`/`useCallback`, 0 React Compiler bailouts, 0 frontend layer violations.
  3. `2972a16de4` — Electron `MessagePort` RPC unification (`apps/desktop/src/rpc/{messagePortRpcProtocol,mainMessagePortRpc,preloadMessagePortRpc}.ts`, `IPC_CHANNELS.RPC_PORT`), main-process V8 `idle_heap_reclaim` (`apps/desktop/src/runtime/idleHeapReclaim.ts`), desktop `H-23` low-memory watchdog (`apps/desktop/src/runtime/lowMemoryWatchdog.ts`), renderer `reclaimOnMemoryPressure` (`apps/desktop/src/window/idleMemoryReclaimWindow.ts`), and web `memory:watchdog` listener (`apps/web/src/lib/idleMemoryReclaim.ts`). `main.ts` = 988 lines, `preload.cts` = 985 lines, `dist/main.js` = 164.4 KiB.
  4. `116f46554e` + `dc0f6b3011` — Rust `H-23` low-memory watchdog (`crates/goat2-host-kit/src/low_memory_watchdog.rs` wired lock-free into `pressure::Monitor`) and `H-24` CLI live WS wait (`crates/goat2-host-cli/src/cli/args/thread.rs` + `crates/goat2-host-cli/src/cli/domains/wait_cmd.rs`). `0` lines touched in `crates/goat2-host-core/src/`, `crates/goat2-host/src/`, `packages/motion/`, PR #5845 files, or PR #5847 files.
- **C (Check):**
  - `cargo fmt --all --check`: PASS.
  - `cargo clippy -p goat2-host-kit -p goat2-host-cli -p goat2-host-ws --all-targets --no-deps -- -D warnings`: PASS (0 warnings).
  - `cargo test -p goat2-host-kit`: PASS (279/279).
  - `cargo test -p goat2-host-cli`: PASS (114/114).
  - `node scripts/metrics/wire/run.ts` + `node scripts/metrics/wire/diff.ts --base origin/goat2 --head HEAD` + `node --test scripts/metrics/wire/wire.test.ts`: PASS (31 scenarios, 0 violations, 0 ratchet problems, 6/6 unit tests).
  - `pnpm --filter @goat2/desktop build` + `node --test apps/desktop/src/...` (bootBundle, ipcChannels, startupImportGraph, mainBootNoReload, mainPostPaint, preload.*, snapShot/ipc, idleMemoryReclaimWindow, messagePortRpc, idleHeapReclaim, lowMemoryWatchdog): PASS (95/95).
  - `pnpm --filter @goat2/web exec vitest run --project unit ...` (perceivedPerfPrewarm, usePerceivedPerfPrewarm, threadPrewarm, idleMemoryReclaim, rowsFilter, entryIsolation, RightPanelTabs, BotSidebar, SettingsNav, SettingsRouteContent): PASS.
  - `pnpm --filter @goat2/desktop typecheck` & `pnpm --filter @goat2/web typecheck`: PASS.
  - `pnpm check:ratchets` (incl. `audit-unwired-seams.ts`, `desktop-i18n.test.ts`, `react-compiler-bailouts`, `check-frontend-layers.py`): PASS (all ratchets green; `goat2-host-src-lines` 14355/14355, `file-lines-over-1000` 0/0, `react-compiler-bailouts` 0/0).
  - `pnpm check:frontend --changed origin/goat2` & `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings).
  - `NOT RUN:` full workspace `cargo test --workspace` and live Electron GUI smoke (Linux headless build box; covered by unit/bundle/VM harnesses and fast CI).
  - **Dual C-Gate Reviews (`antigravity / gemini-4-neon`, `full-access`, `role: "review"`):**
    - Round 1 at `9050959f45`: R1 (`thr_d15f92d18e114b0b9e4625241abe945b`) found 3 P1 + 2 P2; R2 (`thr_df41af23f7ca4dd796911c038ed40229`) found 2 P0 + 1 P1 + 3 P2. All resolved in `26e1400c60`.
    - Round 2 at `26e1400c60`: **R1 PASS (0 P0, 0 P1, 0 P2)** and **R2 PASS (0 P0, 0 P1, 0 P2)**.
- **D (Done):** Opening Ready PR against `goat2` (`0` `ci:*` labels, `merge = false`, merge freeze active), linking & watching Fast CI, and reporting completion via `origin.report`.
