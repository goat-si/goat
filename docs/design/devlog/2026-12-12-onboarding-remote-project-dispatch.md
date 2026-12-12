# 2026-12-12 — First-Time Device Sync, Remote-Machine New Project & First-Dispatch UX

- **Base commit:** `c8b181537517713be2c4e1f4098b372f8046ef1` (`origin/goat2`)
- **Work class:** C3 (cross-surface UX & state-machine polish across `apps/web/src/auth`, `onboarding`, `fleet`, `palette`, `newThread*`, `settings`, and 9-locale `i18n`)
- **Related issues:** `#5517` (Bug 3: newly joined peer appearing grayed out as `"Last known"` with `link.phase === "idle"` and `cached === true` in the Run-on machine picker)

## Comparative Audit Summary (GOAT 1 vs GOAT 2)

Four read-only comparative UX/architecture audits across GOAT 1 and GOAT 2 identified the highest-friction gaps across three tracks:

1. **Track 1 — First-Time Device Sync & Linking the First Machine:**
   - **P0-1 (`apps/web/src/fleet/AddMachineDialog.tsx`)**: The focus-trap/Escape `useEffect` depended on `[busy, onClose, port]` and cancelled `activeCodeJoinRef.current` in its cleanup, immediately self-cancelling every 6-digit code join as soon as `startCodeJoin` transitioned `starting -> verify`.
   - **`#5517` Bug 3 (`apps/web/src/newThreadMachines.ts`, `apps/web/src/NewThreadMachinePicker.tsx`)**: A newly joined online peer with `link.phase === "idle"` and `cached === true` was marked `lastKnown = true` / `available = false`, appearing grayed out (`"Last known"`) and unclickable until `open_machine` was called externally. Opening the picker now wakes up to 4 online idle peers before loading their projects, and selecting a remote machine holds `"focus"` interest inside the existing options effect.
   - **Silent post-join dismissal & Connect clarity (`apps/web/src/auth/cloudAccountClient.ts`, `CloudAuthGate.tsx`, `ConnectProgressRail.tsx`, `AccountMeshJoinPanel.tsx`, `CodeJoinGate.tsx`)**: Added a 3-step Recessed Precision monochrome progress rail (`Sign in · Connect · Ready`), Connect-step heading/subtitle, non-blocking `"Start on this computer"` escape on `waiting_for_online_member` without duplicate footer CTAs, an in-memory `meshJoinCompleted` Ready card (only when the user did not skip locally), exact machine matching (no arbitrary `[0]` fallback), and `AccountJoinDock`/`CodeJoinDock` hoisted outside the `inert` workspace wrapper in `apps/web/src/app/Workspace.tsx`.
   - **Welcome & admission polish (`WelcomePopup.tsx`, `WelcomeMachines.tsx`, `WelcomeShell.tsx`, `HomeAdmissionCard.tsx`, `AccountJoinDock.tsx`)**: Signed-in greeting branch in `WelcomePopup`, post-join connected count & primary Continue in `WelcomeMachines` (with `allowDispatch: false` so SSH inside Welcome never opens New Chat behind the modal), SVG close icon in `WelcomeShell`, formatted 6-digit codes, and aligned verification-code copy.

2. **Track 2 — Start New Project on Another Machine (GOAT 1 Parity):**
   - `apps/web/src/state/environments.ts` and `apps/web/src/palette/addProjectTarget.ts` now feed connected remote machines from `apps/web/src/fleet/fleetFeedStore.ts` (warmed in `V1CommandPalette.tsx`) with live status parity matching `NewThreadMachinePicker`.
   - Opening Add Project outside New Chat (Sidebar `+`, Empty State, `Cmd+K -> Add project`) now opens GOAT 1's `"Choose a machine"` picker when multiple machines are connected, queries `get_machine_new_thread_options` on demand with a `"Connecting to {name}…"` notice and double-click guard, labels remote folder browsing clearly (`"Browse folders on {name}"`), and lands atomically in New Chat targeted to that remote machine + newly added project (`targetNewThreadOnMachine` in `newThreadDraft.ts`, `CreatedProjectAlias.machine` in `state/projects.ts`, and `hooks/useHandleNewThread.ts`).
   - Inside New Chat on This machine, Sources stays 1-click fast while offering `"Add project on another machine…"` directly in the source list without stacking duplicate views.

3. **Track 3 — Seamless First Dispatch:**
   - Added shared `apps/web/src/fleet/dispatchToMachine.ts` (`dispatchToMachine` + one-shot highlight store) wired to exact-matched 1-click `"Start a thread on {name}"` CTAs in `AddMachineDialog` (SSH + Direct link), `AddMachineTailscaleTab`, `CodeJoinGate`, `ConnectProgressRail` (`MeshJoinReadyCard`), and `MachinesSettingsPage`.
   - Enhanced `NewThreadMachinePicker` within `DESIGN.md` §1.1 / §5.1 freezes: opaque `--surface-popover` surface, full-ink medium remote machine name (`collapseWhenCompact={false}`), one-shot highlight ring + polite `sr-only` live announcement, and a 24×24 tooltipped `FolderPlus` button (`data-machine-add-project`) to add a project directly on a remote machine missing the active project or with zero projects.

## Four-Layer Vertical Wiring Summary

| Layer | Files | Responsibility |
|---|---|---|
| **Logic / State** | `newThreadMachines.ts`, `newThreadDraft.ts`, `fleet/fleetFeedStore.ts`, `fleet/dispatchToMachine.ts`, `palette/addProjectTarget.ts`, `auth/cloudAccountClient.ts`, `auth/cloudAccountCodec.ts` | Idle-online peer reachability & bounded auto-wake (`#5517` Bug 3), atomic `targetNewThreadOnMachine`, shared `dispatchToMachine` + highlight store, fleet-backed Add Project machine store/status/capability cache, in-memory `meshJoinCompleted` flag. |
| **Host / Bridge** | `state/environments.ts`, `state/projects.ts`, `palette/palettePort.ts`, `palette/V1CommandPalette.tsx`, `hooks/useHandleNewThread.ts`, `commandPaletteBus.ts`, `components/useCommandPaletteOpenRequests.ts` | Fleet-fed palette environments, machine-aware `CreatedProjectAlias`, `openCommandPalette({ open: "add-project", machine })`, `open_machine` + `"focus"` interest wiring inside existing effect. |
| **Client / UI** | `auth/CloudAuthGate.tsx`, `auth/ConnectProgressRail.tsx`, `auth/AccountMeshJoinPanel.tsx`, `auth/authGateStyles.ts`, `onboarding/HomeAdmissionCard.tsx`, `onboarding/AccountJoinDock.tsx`, `onboarding/CodeJoinGate.tsx`, `onboarding/WelcomePopup.tsx`, `onboarding/WelcomeMachines.tsx`, `onboarding/WelcomeShell.tsx`, `fleet/AddMachineDialog.tsx`, `fleet/addMachine/AddMachinePenTab.tsx`, `fleet/addMachine/AddMachineTailscaleTab.tsx`, `fleet/useAddMachine.tsx`, `palette/command-palette/usePaletteViewNavigation.tsx`, `NewThreadMachinePicker.tsx`, `settings/MachinesSettingsPage.tsx`, `app/Workspace.tsx` | 3-step monochrome `ConnectProgressRail`, Connect-step heading & balanced fingerprint grid, non-blocking waiting escape, P0-1 fix, exact-matched 1-click `"Start a thread on {name}"` CTAs, multi-machine Add Project picker + status parity + loading notice, opaque popover & calm remote pill confirmation. |
| **i18n & Verification** | `apps/web/src/i18n/translations/{en,de,es,fr,ja,ko,pt-BR,ru,zh}/*.json`, unit & Chromium browser tests, Light/Dark/420px Playwright screenshot audit | Full 9-locale parity (10,242 keys, 0 problems), reduced technical jargon, zero ratchet regressions, real Chromium visual verification & iterative visual critique polish pass. |

## Verification Log

Verified on `1b9d010e17f39e0a558fae7178e1273e6dd99615` (code tip; this devlog commit updates only this markdown file):

- `pnpm --filter @goat2/web typecheck` — PASS (exit 0)
- `pnpm check:frontend --changed origin/goat2` — PASS (`5971 files, 0 new, 0 stale, 0 violations`)
- `pnpm check:i18n` — PASS (`9 languages, 10242 keys, 0 missing keys, 0 problems, 0 hardcoded UI text`)
- `pnpm check:ratchets` — PASS (all ratchets pass; `react-compiler-bailouts: 0/0`, `ts-orphan-exports-and-stubs: 254/254`, `ime-enter-guard-missing: 30/31`)
- `node scripts/check-discipline.ts origin/goat2 HEAD` — PASS (`0 finding(s)`)
- `node apps/web/scripts/check-entry-bundle.mjs` — PASS (`entry JS: 9,531,294 B raw, 2,892,334 B gzip`, within budget)
- Focused Vitest unit + unit-compiled (20 files covering `AddMachineDialog`, `AccountMeshJoinPanel`, `CloudAuthGate`, `Welcome*`, `codeJoin`, `accountJoinDock`, `onboarding`, `NewThreadMachinePicker`, `newThreadMachineRaces`, `MachinesSettingsPage`, `v1CommandPalette`, `commandPaletteParity`, `machineInterest`, `i18n/machine`) — PASS
- Chromium browser Vitest (`NewThreadMachinePicker.browser.test.tsx`, `remoteAddProject.browser.test.tsx`) — PASS (12/12)
- Real Chromium Light/Dark/420px Playwright screenshot capture across auth gate, mesh pending, mesh waiting, multi-machine Add Project (`Choose a machine` -> `Add project on cc-07`), and Run-on machine picker dropdown — 0 page errors; dual visual & code pre-PR reviews passed with 0 P0/P1 remaining.
- `NOT RUN:` full Rust workspace tests and mobile iOS Simulator build (no Rust or `apps/mobile/` files changed; backend `#5517` Bugs 1, 2, 4 live in a separate lane).
