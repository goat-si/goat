# 2026-12-09 Track 6A-4: remove dead popup RPCs, unify on `:popup:<n>` tabs

Branch `goat2_track-6a4-dead-popup-rpc-cleanup`, base `origin/goat2` `e02c13d8e7`.

## Audit

- `list_popups` / `adopt_popup` were never in the host contract op list (`crates/goat2-contracts/src/screen_relay.rs`)
  or the host op enum (`crates/goat2-host-screen/src/screen/tabs.rs`), and `crates/goat2-screen-cell` never sends them.
  The only callers were tests.
- Dead surface: `RELAY_POPUP_OPS` and its two cases in `apps/desktop/src/screen/ScreenRelay.ts`;
  `AutomationPort.listPopups` / `adoptPopup` and their bridge methods in
  `apps/desktop/src/preview/automation/AutomationPopupBridge.ts`; the two ops in
  `apps/browser-helper/src/tabActions.ts`, their dispatch in `tabManager.ts` and `handleListPopups` /
  `handleAdoptPopup` in `tabPopups.ts`.
- Kept (live): the registry/TabLife `listPopups` / `adoptPopup` used by `selectTab` auto-adoption, `listTabs`
  popup listing and `Manager.ts`.

## Change

- Removed the dead ops and port methods above. Desktop and browser-helper now refuse both names as `unsupported_op`.
- Browser-helper popups were named `tab-<epoch>-<n>`; they are now `<openerTabId>:popup:<n>` as in Electron's
  `PopupLifecycle.ts` (per-opener numbering from 1, never reused; nested popups count against the top-level opener,
  which is also the reported `openerTabId`). A popup with no resolvable opener keeps a `tab-<epoch>-<n>` id.
- Tests that used the removed port methods now use `listTabs()` / `selectTab({ tabId })`.
- Docs: `apps/browser-helper/PROTOCOL.md` and `docs/parity/goat2-browser-differences.md` describe the shared popup naming.

## Verification

- Red first: the new tests in `apps/browser-helper/test/tabPopups.test.ts` (mock and real headless Chromium) and
  `apps/desktop/src/screen/ScreenRelay.test.ts` ("6A-4") failed on the base (`tab-a5faf5d0-2` instead of
  `<opener>:popup:1`; relay answered `list_popups`), and pass after the change.
- `pnpm --filter @goat2/browser-helper test`: 22 files, 147/147 pass (real headless Chromium test ran).
- `pnpm --filter @goat2/desktop test`: 1316 pass, 2 fail. Both failures (`src/startupImportGraph.test.ts` "desktop IPC
  registration order", `src/mainPostPaint.test.ts` "post-paint work waits for the first window (SB-01)") fail the same
  way on the base `e02c13d8e7` with this change stashed; they check `main.ts` boot order, which this branch does not touch.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` (0 problems): pass.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Secrets: the removed helper handlers masked thread-filled secrets in popup URL/title; `list_tabs` / `select_tab`
  replies keep `scrubPopupUrl` plus static redaction and pass the thread's delivery fence (`fenceReply` in
  `apps/browser-helper/src/deliverySession.ts`), which refuses any reply carrying a filled secret.
- C-Gate (codex `xai/grok-4.7`, xhigh) on `f5aa86b4fd`: APPROVE, no P0/P1. Its P3 (parity doc implied helper summaries
  carry `hidden`) is fixed in the follow-up commit.

