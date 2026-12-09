# Broken wiring and stub sweep (desktop, browser-helper, web Planned)

Opened 2026-12-09. Base: `origin/goat2` `b3a2e624eeb`. Branch: `goat2_fix_broken_wiring_and_dead_planned`.

## Goal

Find the production orphans recorded in `scripts/unwired-seams-baseline.json` (`ts-orphan-exports-and-stubs`), the
`machines-*` entries in `apps/web/src/planned/registry.ts` and the `unwired-stub-placeholders` ratchet items, and wire or
remove each one, with evidence for the choice.

## Baseline & Audit Evidence

Baseline `b3a2e624eeb` (2026-12-09): `ts-orphan-exports-and-stubs` 318, `unwired-stub-placeholders` 41, five `machines-*` Planned
entries. Each finding below is inferred from reading code and checked against its callers with `rg`.

## Decisions

- `egressGuard.ts#attachAgentRedirectEgressGuard`: superseded. Every guest gets `attachAgentEgressGuard` (will-redirect,
  will-navigate and the session `onBeforeRequest` dispatcher) through `createWebContentsEgressRegistry` in `TabLife.ts`.
  Removed; its test now drives `attachAgentEgressGuard`.
- `uploadSecurity.ts#validateUploadFiles`: a dead copy of the validation inside `stageUploadFiles`, the function the upload
  path (`tabActions.ts`) calls. Removed; every refusal case of its test now runs against `stageUploadFiles`.
- `BrowserPermissions.ts`: `MEDIA_BLOCKED_DETAIL` unused (production reads the catalog); `denyUntilDockAsks` was a test
  default (moved into the test). `main.ts` passes the dock bridge's `promptPermission`.
- Computer-use Mini-HUD (`cua/ComputerUseMiniHud.ts`, `cua/ComputerUseHostFeed.ts`, `cua/computerUseFeedModel.ts`,
  `cua-mini-hud-preload.cts`, IPC `CUA_MINI_HUD_STATE` / `ACTION`): retired in `5d98e89c755`; `main.ts` never constructs it
  and no build entry names the preload. Removed. Kept: the legacy `CUA_MINI_HUD_GET_ENABLED` / `SET_ENABLED` handlers
  (answer `false`) and the `hud*` desktop catalog keys, because `setDesktopUiStrings` rejects a whole catalog that holds
  one unknown key (an older web bundle would turn every native string English).
- `residencyNotice.ts`: the active-run quit prompt helpers were replaced by `quitPrompt.ts` (used by `main.ts`); removed.
  `decideWindowCloseResidency` / `markFirstCloseNoticeShown` stay for `tray/trayResidency.ts`.
- Menu-bar residency is built but off (`attachCloseToTray`, web `residencyStore`, `MenuBarResidencyPrompts`; the preload
  exposes no `setMenuBarResidency`). Left as is: turning it on changes what closing the window does (owner decision).
- Settings › Machines Planned shells: `machines-run-agents`, `machines-connect`, `machines-phone-notifications` had no host
  command behind them; `machines-pairing` and `machines-add` were fallbacks for hosts without `host_status.phones` /
  `sshConnect` (the production host serves both). All five removed with their 17 i18n keys; the page now draws only
  what the host serves.
- `unwired-stub-placeholders` (41): every item is an honest refusal for an unbuilt feature (`freshSession`, webhook
  schedules, `stopCascade`, missing feeds), an older-host compatibility check, a debug log or a regression guard in a
  test. Unchanged; rewording them would only hide them from the ratchet.
- The e2e `planned-badge-contrast.spec.ts` measured the `machines-connect` badge, which is gone, and no Planned badge is
  reachable in the demo host. Its check moved to
  `apps/web/src/v1/seam/components/files/BinaryFilePreview.browser.test.tsx` (the shipped `files-archive` badge, same
  4.5:1 / 12px / no-clip assertions, light and dark).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_broken_wiring_and_dead_planned` | broken-wiring sweep lane | desktop, browser-helper, web Planned, docs | tip in the pull request (2026-12-09) |

## Verification Proofs

- `node scripts/audit-unwired-seams.ts --update-baseline`: `ts-orphan-exports-and-stubs` 318 -> 303.
- `pnpm -r --if-present typecheck`: exit 0. `pnpm check:ratchets`: exit 0 (`unwired-stub-placeholders` 41 / 41).
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `pnpm check:i18n`: 0 problems.
- `apps/desktop` `pnpm test`: 1166 pass, 0 fail, 4 cancelled; the same 4 (`BrowserSession.test.ts`,
  `tray/stopComputerUse.test.ts`) cancel on the base `b3a2e624eeb`.
- `apps/browser-helper` `pnpm test`: 135 pass. `apps/web` unit (settings, fleet, bot-home, planned, design
  compliance): 862 pass. The new browser test fails with a 10px badge and passes at 12px.
- Playwright: `e2e/ux-color-controls.spec.ts` 12 pass (R6 now measures the live "Connections on this network" row).
  The new Settings › Machines assertions pass when reached through the sidebar's Computers row.
- GOAT browser on the demo host: Settings › Machines shows 0 Planned tags, 0 switches, no Add a machine and no Devices
  section; machine details stay live.

## Open Gaps

- `e2e/fleet.spec.ts`: all 7 tests stop at `getByTitle("Fleet")` because Fleet is not on the default rail; this fails the
  same way for tests this change does not touch (Fleet Table, G27). Not fixed here.

NOT RUN: full `apps/web` unit suite, the whole Playwright suite, the desktop dev-app build.
