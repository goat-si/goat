# Browser Use P3-09 Escape/cancel and P3-08 HiDPI audit

## Goal
When the person presses Escape or clicks in an agent tab (taking control), the host stops a cell, or the
deadline passes partway through an agent click, key press or drag, the page is left with no held mouse
button or key and the agent gets a truthful receipt. Agent point coordinates stay aligned with CSS pixels
under device scale factors other than 1. Scope: `apps/desktop/src/screen/`, `apps/desktop/src/preview/automation/`.

## Baseline & Audit Evidence
Baseline `origin/goat2` 3676f7f336 (2026-12-09). Inferred from reading code at that commit:

- Multi-step input sends press and release as separate lease steps: `apps/desktop/src/screen/ScreenTabOps.ts`
  `clickAt` (mouseMoved, mousePressed, mouseReleased), `press_key` (keyDown, keyUp),
  `apps/desktop/src/screen/ScreenTabDrag.ts` `executeDragSequence` (press, moves, release).
- A person's trusted guest input flips the tab controller to human (`apps/desktop/src/preview/Input.ts`
  `handleHumanInput`); the port then ends every lease of the tab with `user_in_control`
  (`AutomationPorts.ts` onState). The next step is refused, so the release never goes out: the button or key
  stays held in the page. A host Stop (clock to infinity) or a passed deadline fails the release step the same way.
- `admitLeaseCall` checks `leaseLive` before the controller (`AutomationPort.ts:717`), so a lease ended by a
  takeover before its first input refused as `lease_lost`; the host pauses the cursor as Takeover only on
  `user_in_control`/`not_in_control` (`crates/goat2-host-screen/src/screen/tabs.rs`).
- GOAT 1 @ 916b5ccc1b2: `apps/server/src/preview/actionChannel.ts:113-128` `resetPressedInput` sends
  `Input.cancelDragging` then `mouseReleased` at the press point, used by `actionClick.ts:12-19` and
  `pointerInput.ts:77-94` when a person cut in or the input failed while held.
- P3-08: every agent point path (click, hover, scroll x/y, drag from/to/path, wait_for point) goes through
  `toCssPoint` (`ScreenTabVerify.ts:386`, `ScreenTabOps.ts:290`) with the scale of the last full screenshot;
  region screenshots do not overwrite it, matching the host cursor fraction test
  (`crates/goat2-host-screen/src/screen/tabs/tests.rs` Retina case). Live-view input is mapped host-side by
  `viewportWidth`. No desktop-side P3-08 defect found in scope.

## Decisions
- Track held input in the CDP lease itself (`AutomationHeldInput.ts`, wired at `AutomationPorts.ts:577`), so
  every caller (click, press_key, drag, set_value, future ops) is covered. On any lease end except a closed or
  replaced page (`AutomationPorts.ts:604`), and for a press that lands after the lease ended mid-send
  (`AutomationPorts.ts:593`), send `Input.cancelDragging`, `mouseReleased` at the press point (buttons 0) and
  `keyUp` on the leased session, inside the agent input injection window (GOAT 1 parity above).
- An intercepted HTML5 drop that dispatched consumes the press (`AutomationPorts.ts:706`): no release follows it.
- A lease ended by a controller change refuses as `user_in_control`/`not_in_control` (`AutomationPorts.ts:596`);
  other end reasons keep `lease_lost` (existing `AutomationPorts.test.ts` I2 expectation unchanged).
- Mid-sequence outcomes stay `unknown`/`lost_channel`: the press landed, so a refusal would claim nothing was sent.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_p3-09-escape-hidpi | Part 6 Browser Use lane | red tests d9b163a770, fix d1a626e509 | see PR (2026-12-09) |

## Verification Proofs
- Red first on d9b163a770: `node --test src/screen/ScreenTabHeldInputCancel.test.ts` (apps/desktop) -> 5 fail / 1 pass
  (no release sent; refusal said `lease_lost`). The intercepted-drop case fails with the consume line removed.
- On d1a626e509: same file 7/7 pass; `node --test 'src/**/*.test.ts'` (apps/desktop) 1256 pass, 0 fail, 1 skipped;
  `pnpm typecheck` (apps/desktop) clean; `pnpm check:ratchets` exit 0; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts` 0 findings.
- NOT RUN: live Electron run with a real person Escape on a Retina and a Windows 125%/150% display; Windows/Linux
  desktop suites; full CI lane.

## Open Gaps
- P3 (out of scope, `apps/desktop/src/preview/Screencast.ts`): the screenshot CSS width comes from the layout viewport
  `clientWidth`, which excludes a classic (non-overlay) scrollbar while the captured image includes it, so a resize to
  CSS width can compress the image by the scrollbar width on Windows. Next: measure on a Windows 125% display.
- Waits between polls (`wait_for`, target timeouts) notice a takeover at the next poll, at most about 100 ms later.

