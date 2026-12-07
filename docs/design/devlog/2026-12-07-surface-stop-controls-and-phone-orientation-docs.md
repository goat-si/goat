# Surface Stop Controls & Phone Orientation Guidance

## Goal
- Clicking **`Stop · Esc`** (or pressing `Escape` on a focused card) on any floating live preview card stops/pauses agent control of **that surface** (Desktop Computer Use, Browser tab, or Physical/Simulated Device) without killing the active chat turn (`stop_thread`).
- Clicking the top-bar **`Stop all`** button (`AgentScreenCardsToggle`) includes active devices alongside desktop and browser sessions, and pauses/stops each surface without calling `stop_thread`.
- Agents receive clear `agent-device orientation <portrait|landscape>` guidance (noting `rotate` was renamed to `orientation`, while `gesture rotate` is two-finger rotation) in `device.open` quick-start and built-in phone skills (`phone-use/SKILL.md` and `references/phone.md`).

## Baseline & Audit Evidence
- Baseline: `1fcdc7f21af` (`origin/goat2`, 2026-12-07).
- **Reported** (owner, 2026-12-07): clicking red `Stop · Esc` on a floating preview card terminated the chat turn (`stop_thread`) instead of pausing/stopping the iPhone / Browser / Computer Use surface, and agents lacked `agent-device orientation <portrait|landscape>` guidance.
- **Inferred from code audit** (`1fcdc7f21af`):
  - `apps/web/src/v1/seam/goat2/preview-sessions/PreviewSessionStack.tsx:716-719`: `stopCard` unconditionally dispatched `client.command({ type: "stop_thread", threadId: card.threadId })` for all card kinds; per-card `Escape` (`:527-531`) routed directly to `stopCard`.
  - `apps/web/src/v1/seam/goat2/preview-sessions/AgentScreenCardsToggle.tsx:37-53`: `canStop` omitted active device sessions (`hasDevice`), and `handleStopAll` sent `stop_thread` for active browser threads.
  - `apps/web/src/v1/seam/goat2/preview-sessions/PreviewSessionStack.tsx:77-85`: `resumePhysicalDevice` only called `refresh()` on Android instead of `deviceAndroidResume`, and simulators/emulators had no host pause/resume endpoint that preserved the session card.
  - `crates/goat2-host-device/src/device/agent.rs:512-586`, `crates/goat2-host-skills/src/skills/references/phone.md`, and `crates/goat2-host-skills/src/skills/phone_use.rs`: no `agent-device orientation <portrait|landscape>` documentation.

## Decisions
- **Shared surface stop helpers (`surfaceStopControls.ts`)**: Keep `PreviewSessionStack.tsx` and `AgentScreenCardsToggle.tsx` aligned on one surface-dispatch implementation (Desktop -> `stopComputerUse`, Browser -> `noteExplicitBrowserTakeover` + `setDesktopExplicitHumanTakeover` + `handoff_take_over`, Device -> `devicePhysicalPause` for physical iOS or `devicePause` for physical Android / iOS Simulator / Android Emulator). Keep `unresolved` as the sole `stop_thread` fallback for hung calls whose target metadata has not resolved yet.
- **Host-side uniform device pause/resume outside `physical_ios/`**: Generalize `DeviceServiceInner::android_paused` to `paused_devices`, add operator-only `POST /api/device/pause` and `POST /api/device/resume` routes (bearer + origin checked, 4096 B body cap, `deny_unknown_fields`), and enforce `is_device_paused` inside `AgentDaemonProxy` (`403` JSON-RPC `device_paused`) while keeping `state.sessions` intact so preview cards flip cleanly to `Paused` / `Resume`. Keep `POST /api/device/physical-ios/{udid}/pause|resume` and `POST /api/device/android/resume` fully backwards-compatible.
- **Orientation docs outside `instructions.rs`**: Add `agent-device orientation <portrait|landscape>` to `agent_device_quick_start`, `references/phone.md`, and `PHONE_USE_SKILL_MD` (L2), leaving `PHONE_USE_SKILL_CORE` (L0) and `crates/goat2-host-core/src/core/instructions.rs` untouched to respect the 4,000 B Codex cap and Bot session fingerprint.

- **Local Independent Review R1 (`6a62f8a3dfb`, Pure Neon)**: `APPROVE` (0 P0/P1). Addressed all 3 P2 polish items before opening the PR:
  1. Made non-physical-iOS `pause_device` / `resume_device` / `resume_physical_android` atomic under a single `self.inner` lock alongside `agent_proxy.set_device_paused(...)` and SSE broadcast (`crates/goat2-host-device/src/device/mod.rs`).
  2. Matched `stream_proxy.rs` in physical iOS `pause_device` / `resume_device` (always `sync_physical_ios_policy` even on partial error; call `update_physical_ios_policy` on success to clear `wait_auth`).
  3. Restricted synthetic `card:` browser takeover fallback keys to cards with zero resolved runtime tab IDs (`isBrowserCardTakenOver`, `stopBrowserCard`, `resumeBrowserCard` in `apps/web/src/v1/seam/goat2/preview-sessions/surfaceStopControls.ts`), and added symmetric `{ ok: false }` reporting on device resume in `PreviewSessionStack.tsx`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_neon_stop_card_surface_control_and_orientation_guide` | Pure Neon stop-control & orientation lane | `preview-sessions/`, `seam/state/device.ts`, `crates/goat2-host-device/src/device/` (non-`physical_ios`), `crates/goat2-host-skills/` | R1 `6a62f8a3dfb` + P2 polish commit on branch tip (2026-12-07) |

## Verification Proofs
- **Observed (Red-First on `1fcdc7f21af`)**:
  - `pnpm --filter @goat2/web exec vitest run src/v1/seam/goat2/preview-sessions/{PreviewSessionIntegration,AgentScreenCardsToggle,AgentScreenCardsToggle.device}.test.tsx` -> 5 failed (reproducing `stop_thread` and missing device pause/stop-all).
  - `cargo test -p goat2-host-device --lib quick_start_covers_hands_free_and_android_accessibility` -> failed (`missing orientation <portrait|landscape>`).
- **Observed (Green after fix)**:
  - `pnpm --filter @goat2/web exec vitest run src/v1/seam/goat2/preview-sessions/` -> 21 test files passed (21), 132 tests passed (132) including Chromium browser tests.
  - `cargo test -p goat2-host-device --lib` -> 183 passed, 0 failed, 1 ignored.
  - `cargo test -p goat2-host-skills --lib` -> 52 passed, 0 failed.
  - `cargo fmt --check` -> exit 0.
  - `cargo clippy -p goat2-host-device -p goat2-host-skills --all-targets -- -D warnings` -> exit 0.
  - `.dSYM` count under `target/debug/deps/` -> `0`.
  - `pnpm -r typecheck` -> exit 0 (44 workspace packages).
  - `pnpm check:ratchets` -> exit 0.
  - `python3 scripts/v1-lift.py --check` -> `1455 lifted, 252 bridges, 56 externals, 0 problems`.
  - `node scripts/check-discipline.ts origin/goat2` -> `discipline: 0 finding(s)`.
- **NOT RUN:** Full workspace `cargo test --workspace` (scoped to affected crates `goat2-host-device` and `goat2-host-skills` + full TS typecheck/ratchets/preview-sessions suite); live packaged macOS app manual click-through.

## Open Gaps
- Cross-lane follow-up (outside this lane's disjoint write boundary): `sync_state_to_engine` in `crates/goat2-host-core/src/core/phone_policy.rs` / `crates/goat2-host-screen/src/screen/phone_engine.rs` propagates pause to `PhoneEngine` but has no resume hook yet (pre-existing for physical iOS as well).
- Complete R2 review confirmation, open unmerged PR targeting `goat2`, and wait for 100% green Fast CI.
