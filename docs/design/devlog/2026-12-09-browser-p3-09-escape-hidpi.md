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
Line pins below are at 18ab19383a.

- Track held input in the CDP lease itself (`AutomationHeldInput.ts`, wired at `AutomationPorts.ts:630`), so
  every caller (click, press_key, drag, set_value, future ops) is covered. On any lease end except a closed or
  replaced page (`AutomationPorts.ts:662`), and for a press that lands after the lease ended mid-send
  (`AutomationPorts.ts:651`), send `Input.cancelDragging`, `mouseReleased` at the press point (buttons 0) and
  `keyUp` on the leased session, inside the agent input injection window (GOAT 1 parity above). Focus emulation
  stays on until that release went out, so CDP keys still reach the page.
- Ordering (A-Gate P0, C-Gate P0, both Grok 4.7 xhigh): the injection window awaits a wake (and keys a focus probe)
  before sending, and a press may still be in flight when its lease is superseded. Each tab keeps its pending
  releases and its in-flight agent input sends (`AutomationPorts.ts:181`, flight begun at `AutomationPorts.ts:733`
  and settled after `noteHeld`). A new lease waits for both, bounded at 1000 ms, at its start and after superseding
  an older lease (`AutomationPorts.ts:604`, `AutomationPorts.ts:618`). A release outlived by the bound is fenced
  into a no-op so it cannot let go of the next press; a failed wake still sends the release on the session.
- An intercepted HTML5 drop consumes the press before it is sent (`AutomationPorts.ts:771`, A-Gate P1): a takeover
  while the drop is in flight sends no reset; a drop refused before sending puts the press back (or releases it when
  the lease ended).
- A lease ended by a controller change refuses as `user_in_control`/`not_in_control` (`AutomationPorts.ts:654`);
  other end reasons keep `lease_lost` (existing `AutomationPorts.test.ts` I2 expectation unchanged).
- Mid-sequence outcomes stay `unknown`/`lost_channel`: the press landed, so a refusal would claim nothing was sent.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_p3-09-escape-hidpi | Part 6 Browser Use lane | red d9b163a770, fix d1a626e509, A-Gate red 1720e45a85 and fold f2d75dec37, C-Gate red e5a6d3f32c and fold 18ab19383a | see PR (2026-12-09) |

## Verification Proofs
- Red first on d9b163a770: `node --test src/screen/ScreenTabHeldInputCancel.test.ts` (apps/desktop) -> 5 fail / 1 pass
  (no release sent; refusal said `lease_lost`). The intercepted-drop case fails with the consume line removed.
- A-Gate red on 1720e45a85: the in-flight drop and release-ordering cases fail (reset after the drop; old release at
  index 13 after the next press at 9).
- C-Gate red on e5a6d3f32c: the supersede-while-press-in-flight case fails (old release at 9 after the new press at 7).
- On 18ab19383a: same file 10/10 pass; `node --test 'src/**/*.test.ts'` (apps/desktop) 1260 pass, 0 fail, 1 skipped;
  `pnpm typecheck` (apps/desktop) clean; `pnpm check:ratchets` exit 0; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts` 0 findings.
- NOT RUN: a test for the 1000 ms timeout fence (covered by reading only, to keep real time out of the suite); live
  Electron run with a real person Escape on a Retina and a Windows 125%/150% display; Windows/Linux desktop suites;
  full CI lane.

## Open Gaps
- P2 (C-Gate round 2, fix forward): when the in-flight wait in `awaitHeldInputSettled` hits its 1000 ms bound,
  nothing is fenced yet (the late press has not been noted), so its later release can let go of the next lease's
  button. Next: on a timed-out flight wait, mark a per-tab generation that `releaseHeld` copies into its fence as stale.
- P2 (C-Gate round 2, fix forward): `raceCdpSendWithDialog` returns when a dialog wins while the send is still going
  (`AutomationLeaseHelpers.ts`), so the flight ends before the press lands. Next: tie the flight to the inner send.
- P2 (A-Gate/C-Gate, fix forward): a takeover after the first `mouseMoved` of a click is reported unknown (true: an
  input landed), so the host does not pause the cursor as Takeover; the next call is refused `user_in_control` and
  pauses it.
- P2 (fix forward): `runWithDragIntercept` turns `Input.setInterceptDrags` off in a finally without awaiting, which can
  pass a reset's `cancelDragging`.
- P3 (out of scope, `apps/desktop/src/preview/Screencast.ts`): the screenshot CSS width comes from the layout viewport
  `clientWidth`, which excludes a classic (non-overlay) scrollbar while the captured image includes it, so a resize to
  CSS width can compress the image by the scrollbar width on Windows (inferred from reading code). Next: measure on a
  Windows 125% display.
- Waits between polls (`wait_for`, target timeouts) notice a takeover at the next poll, at most about 100 ms later.
