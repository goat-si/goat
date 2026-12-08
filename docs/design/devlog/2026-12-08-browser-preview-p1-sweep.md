# Browser preview P1 sweep: screenshot wedge, JS dialogs, agent typing

## Goal
Four live browser-preview defects from the 2026-12-08 dogfood stop reproducing: a tab whose screenshots wedge
for minutes behind a silent cross-process iframe, an automation call that hangs ~29 s while a `confirm()`/`prompt()`
is open, `dialog("accept")` failing as `unavailable` after an alert was auto-accepted, and agent typing in a tab
handing the tab to the person (`user_in_control`) every time.

## Baseline & Audit Evidence
Baseline `025fedd378` (origin/goat2). Symptoms reported by the coordinator from the dogfood run; root causes below
inferred from reading code at that commit and confirmed by red-first tests (observed).

- Screenshot wedge: `apps/desktop/src/preview/CaptureRedaction.ts:235-236` sent every CDP command with no deadline;
  a nested `Target.setAutoAttach` (`:548`) that never answered held the per-tab capture lock
  (`Screencast.ts` `withCaptureLock`) and the module-level auto-attach hold until the tab closed.
- Confirm hang: `automation/AutomationLeaseHelpers.ts:225-237` awaited `Emulation.setFocusEmulationEnabled` for
  every lease (`automation/AutomationPorts.ts:738`) with no dialog guard or deadline; a paused dialog blocks the
  renderer, so the command never answered, including for the dialog answer's own lease.
- Alert unavailable: `automation/AutomationPorts.ts:857` put `observedDialog`, which falls back to recently
  auto-accepted alerts (`BrowserJavaScriptDialogs.ts:428-434`), into `Observation.dialog` ("an open dialog").
- Agent typing: `Input.ts:355` kept an injected key's expected echo pending only 150 ms after the injection
  settled; the guest's keydown report is handled asynchronously, often later, and then counted as human input
  (3 s typing hold). The agent echo queue shared a 16-entry cap (`Input.ts:335`), so typing bursts dropped entries.
- Dropped from this lane (coordinator, 2026-12-08): the second sequential desktop-app click stalling ~5 s; its
  cause is in the external computer-use driver and is fixed there.

## Decisions
- Capture commands get 2 s; the full `DOM.getDocument` and the text collect, whose cost grows with the page, get
  8 s. A child session that misses a deadline is not asked again in that capture (its frames stay masked); a miss
  on the top frame refuses the capture. Nested auto-attach is asked in parallel waves so stalls do not add up.
- A deadline does not cancel a command (review round 1): a timed-out `showOwner` counts as shown, and a shown frame
  that can no longer be checked refuses the capture (review round 2), using the `subframe-navigated` reason so the
  existing single retry keeps that frame hidden.
- `AnnotationCapture.test.ts` waits for the captured event instead of a fixed 80 microtask turns, because the
  deadline wrapper adds a turn per command.
- Agent key echoes stay pending 1 s (`AGENT_INPUT_ECHO_TTL_MS`), consumed once; unmatched keys and repeat presses
  still count as human. Agent echo cap 128.
- Focus emulation is skipped while a dialog is open, given up when one opens mid-flight, bounded by 2 s and turned
  off again if it lands late. `observe()` reports a dialog only while one is open.
- Final review: a replaced lease's late rollback could turn off the focus emulation its replacement had turned on,
  and a single "owner" could not cover refused enables or leases from two automation ports. Each tab now keeps the
  set of leases that want focus emulation (`focusEmulationClaim`): a lease joins right before its enable and leaves
  when it gives up or ends, and the one that leaves the set empty sends the disable at once. The debugger runs
  commands in send order, so its last applied command is an enable while any lease wants emulation and a disable
  once none does.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_wave_l_tab_shot_wedge_calc_click` | browser preview lane | the four fixes above | see the READY report (2026-12-08) |

Commits: `771056bd47` capture deadlines, `9b8b22ab2f` timed-out unmask counts as shown, `75aaec8c1d` shown frame
that cannot be checked refuses, `94af36aefd` agent key echoes, `c8d0bd0ee1` JS dialogs, then the focus emulation claim fix (see the READY report for the head).

## Verification Proofs
- Red first (observed): the 8 new `CaptureRedaction.test.ts` tests failed on the code before each fix (4 as
  "wedged", 4 as "Missing expected rejection"); `Input.test.ts` 2 new tests failed on baseline `Input.ts`; 5 new
  dialog tests (`AutomationLeaseHelpers.test.ts`, `AutomationPorts.test.ts`) failed on baseline sources; the
  focus emulation claim tests failed on the earlier fixes (a stray disable after the replacement's enable; emulation
  left on after a refused replacement enable; emulation turned off while another port's lease was live).
- On `c8d0bd0ee1`: `cd apps/desktop && pnpm test` -> 1205 tests, 1200 pass, 0 fail, 5 skipped;
  `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- NOT RUN: live Electron reproduction of any of the four defects; heavy real pages against the capture deadlines.

## Open Gaps
- Confirm the capture deadlines on heavy real pages in the next dogfood run (risk: a screenshot refused on a page
  whose full DOM read takes over 8 s).
- An agent key echo that never arrives (focus inside a cross-origin iframe) can swallow one human press of the same
  key within 1 s.
