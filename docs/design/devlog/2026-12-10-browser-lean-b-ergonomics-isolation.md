# 2026-12-10 — Browser tab ergonomics and isolation (Browser-Lean-B)

Branch `goat2_browser-lean-b-dx-emulate-incognito`, base `origin/goat2` at `9987bb71b2` (after #5067).
Six items, Desktop Electron and the headless helper kept at parity.

## What changed

| # | Item | Where |
|---|---|---|
| 1 | `tab.observe({ query })`: a string is `{ text }`, or `{ text, role, name }`; every given field must match (case-insensitive substring). The headless page script filters by role only; name and text are matched after redaction and after the delivery step (Desktop: on the observation admitted by `DeliverySession`; helper: after `fenceReply`), so a guess at a redacted value never decides which elements come back. A query read is always fresh and never moves the Desktop diff base. | `crates/goat2-contracts/src/screen_relay/ergonomics.rs`, `screen_relay.rs`; `crates/goat2-screen-cell/src/prelude.js`; `crates/goat2-host-screen/src/screen/tabs/request_input.rs`; `apps/browser-helper/src/domScripts.ts`, `tabExtraActions.ts`, `tabManager.ts`; `apps/desktop/src/preview/automation/AutomationSecretFence.ts`, `AutomationPorts.ts`, `apps/desktop/src/screen/ScreenRelay.ts` |
| 2 | Headless `emulate` (viewport, touch, media, network) with state on the managed tab; a reset returns to 1440x900 and default media. `tab.setViewport(w, h, opts)` shorthand. | `apps/browser-helper/src/tabExtraActions.ts`, `tabHandle.ts`; `prelude.js` |
| 3 | Bounded `setTimeout(fn, ms)` / `clearTimeout(id)` on the cell's sleep timers: function only, shared pending-timer cap, never past the cell deadline, a throwing callback fails the cell. Due timers now fire in wake order. | `prelude.js`; `crates/goat2-screen-cell/src/protocol/engine.rs`, `evaluate.rs` |
| 4 | `tab.observe()` keeps screenshot points; plain `{ x, y }` on tab click/hover/drag is a CSS point (`coordinateSpace: "css"`, no screenshot needed); `Drag` carries `steps` and `path`; the helper drags one continuous press through every path point. | `prelude.js`; `screen_relay.rs`; `request_input.rs`; `apps/browser-helper/src/tabDrag.ts`, `pageAdapter.ts` |
| 5 | A completed cell that names no imageRef gets its latest capture; `screen.emitImage(shot)` names more. Failed or stopped cells attach none; a cell that filled a secret (tab, app or phone fill) attaches only what it named. Selection moved out of host-core. | `crates/goat2-host-screen/src/screen/cell_images.rs`, `supervisor.rs`; `crates/goat2-host-core/src/core/mcp_ops/screen_run.rs` |
| 6 | Per-tab incognito: the helper opens each incognito tab in its own context, closed with its last page (popups included), and refuses a named profile as `unsupported_op`; the host lets incognito reach the helper. Desktop folds the tab's runtime id into the in-memory partition digest (config IPC, clear-data IPC, agent-side partition check, web config cache). New `clear_storage` op (current origin only) on both backends. | `apps/browser-helper/src/tabManager.ts`; `crates/goat2-host-screen/src/screen/browser_helper/fallback.rs`; `apps/desktop/src/preview/BrowserSession.ts`, `ipc.ts`, `preload.cts`, `automation/AutomationLeapfrogActions.ts`, `automation/AutomationClearStorage.ts`, `apps/desktop/src/screen/ScreenTabLeapfrog.ts`; `apps/web/src/v1/seam/browser/previewWebviewConfigState.ts`, `apps/web/src/v1/browser/HostedBrowserWebview.tsx`, `apps/web/src/v1/seam/goat2/browser/V1BrowserTab.tsx` |

New API docs live in the on-demand references (`crates/goat2-host-skills/src/skills/references/sites.md`,
`workflows.md`); the resident prompt is unchanged (prompt budget stays 15206/15206).

## Review

Two rounds (Codex gpt-6.1-terra, xhigh). R1 P1: the query matched raw text before redaction (oracle for redacted
values). R2 P1: the Desktop filter still ran before delivery masking (prefix projection, cross-call tail) and the
draft role filter weakened cross-slot masking. Both fixed with regression tests that failed before the fix
(`apps/desktop/src/preview/automation/ObservationQueryDelivery.test.ts`, `apps/browser-helper/test/tabLeanB.test.ts`).
R1 P2s fixed: phone login fill marks the cell, incognito popups keep their context.

Fix forward (P2): a query filters within the observation's element cap, so a match beyond the cap is not returned
(the observation reports `truncated`).

## Verification

- `cargo test -p goat2-contracts` (113 lib), `-p goat2-screen-cell` (all), `-p goat2-host-screen --lib` (430, 1 pre-existing ignore), `-p goat2-host-skills`, host-core `mcp_ops::handoff screen_run screen_images` (27).
- `pnpm --filter @goat2/browser-helper exec vitest run` (184); desktop `node --test src/screen/*.test.ts src/preview/BrowserSession*.test.ts src/preview/ipc.test.ts src/preview/automation/*.test.ts`; web `vitest run --project unit src/v1/seam/browser/previewWebviewConfigState.test.ts` (3).
- `pnpm -r typecheck` exit 0, `pnpm check:ratchets` pass (host-core 152054/152090), `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings, `cargo fmt --all --check`, clippy `-D warnings` on contracts, screen-cell, host-screen, host-skills (all targets) and host-core (lib).

NOT RUN: clippy on host-core test targets (`crates/goat2-host-core/src/core/commands/computer_use_install_tests.rs` fails `-D warnings` on the base commit, untouched here). NOT RUN: live Desktop app and live headless browser end to end; browser e2e suite; cross-platform full CI.
