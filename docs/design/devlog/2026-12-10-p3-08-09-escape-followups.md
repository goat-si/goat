# P3-08 / P3-09 follow-ups: browser Escape layering and outlived in-flight press

## Goal
One Escape has one owner when a browser or desktop preview card is expanded: a popover or dialog above the card
closes first, and only an Escape nothing else owns collapses the card. A new CDP lease that stops waiting for an
older lease's in-flight press can never have that press's late release let go of its own button.

## Baseline & Audit Evidence
Baseline `origin/goat2` b838f67178 (2026-12-10). Already covered at that commit:

- P3-08 HiDPI: host cursor viewport separates Retina screenshot pixels from CSS (#4679,
  `crates/goat2-host-screen/src/screen/tabs/cursor.rs` `extract_explicit_css_viewport`); desktop agent points go through
  `toCssPoint` with the last full screenshot's scale (`apps/desktop/src/screen/ScreenTabVerify.ts` `toCssPoint`). The browser
  helper creates every context with a fixed viewport and no device scale factor (`apps/browser-helper/src/tabManager.ts`
  `newContext`), so its screenshot pixels are CSS pixels and its `page.mouse` points need no mapping. No defect left.
- P3-08 cursor capture-cancel privacy race: fenced in the CUA engine (`7d45068e3d`, `docs/backlog/P1.md` DONE).
- P3-09 held input: Escape/takeover, Stop and deadline release held CDP input (#4804,
  `apps/desktop/src/preview/automation/AutomationHeldInput.ts`).
- W4-3 (#4847): nine-tier Escape coordinator (`apps/web/src/v1/seam/goat2/cua/escapeCoordinator.ts`); only the emergency
  stop and the device preview register with it (W4-3 devlog Open Gaps).

Remaining, confirmed:

1. Web: the expanded preview card collapses on Escape from its own window capture listener
   (`PreviewSessionStack.tsx` `onEscape` effect, plus the article's `onKeyDown`). It runs before any popover or dialog above
   the card, so with the card's session-info popover open one Escape collapsed the card and left the popover open
   (jsdom screen probe on b838f67178: `popup after true, expanded false`). The same happens to an app dialog or menu opened
   over an expanded card.
2. Desktop: `awaitHeldInputSettled` waits at most `HELD_RELEASE_WAIT_MS` for an older lease's in-flight input. When that
   bound passes, the new lease starts and presses; the old press then lands, `noteHeld` sees its lease ended and releases it
   with a fresh, unfenced release, which lets go of the new lease's button (#4804 devlog Open Gaps, P2 one).

Not fixed here: the dialog race in `raceCdpSendWithDialog` (Open Gaps). Not defects: the un-awaited `Input.setInterceptDrags`
off and the unknown receipt after a mid-click takeover report true states. GOAT 1 (916b5ccc1b2) has no browser Escape stop
beyond the person's input taking the tab (`apps/desktop/src/preview/GuestInput.ts`), which GOAT 2 already does.

## Decisions
- Card collapse joins the coordinator as `overlayPanel` (`useEscapeLayer` in `PreviewSessionStack.tsx`). It claims a bare Escape
  only while no card's session-info popover is open, the key does not come from inside a dialog, alert dialog, menu or
  listbox, and no such popup is open anywhere in the document (`[data-open]`, A-Gate P2: focus left on a trigger or outside an
  unregistered popover). The article's own Escape handler is gone (the coordinator layer covers a focused card, and a React
  portal would bubble the popover's Escape into it). Chords and IME keep their tiers: modifiers never claim, and the
  coordinator skips composing keys for this layer.
- A-Gate P1 (Codex gpt-6.1-terra xhigh): fencing only the release was not enough. Input of a lease that ended while its
  injection window waited for a wake (takeover, or a newer lease stopped waiting) must not reach the page: the send checks the
  lease right before dispatch and refuses with the truthful reason (`NOT_DISPATCHED`, `AutomationPorts.ts` `innerSend`).
- An in-flight send the newer lease's bounded wait outlived is marked so (`createHeldInputTracker` in `AutomationHeldInput.ts`).
  If its press lands while a lease on the tab is live, the live lease takes the release over and lets go of both when it ends
  (`mergeHeldInput`, each button and key once), so neither its button nor an old key stays held.
- The per-tab bookkeeping moved out of `AutomationPorts.ts` (989 lines at base, 960 now; file-size ratchet).
- C-Gate round 1 P1s (Codex gpt-6.1-terra xhigh): the direct guest key path awaits its session and a focus probe before
  `sendInputEvent`/`insertText`, so the lease check moved into the actual send: `dispatchDirectInput` takes an `admit` callback
  that `GuestDirectKeyInput.ts` runs right before the guest receives the input, and the CDP fallback is admitted again. Live
  leases are counted per tab across ports (`openLease`/`hasLiveLease`), since a reconnect leaves the old port's sends in
  flight while a new port leases the tab.
- `crates/goat2-host-core/src` untouched. GOAT 1's Shift+Escape blur in `ServerBrowserSurface.tsx` belongs to a remote page a
  person types into; GOAT 2 has no web surface that sends keys to a remote browser (`serverBrowserStream.ts` has no consumer,
  `RemoteBrowserLiveView.tsx` shows pictures only), so there is nothing to blur.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/3aff0cdc | Part 6 P3-08/P3-09 lane | items 1 and 2 | see PR (2026-12-10) |

## Verification Proofs
- Red first: fc48304b34 (Escape over the card's popover and an app dialog; outlived press release) and 5c7d32bd91 (A-Gate:
  takeover during the wake, outlived key, button released once when the live lease ends, popup open elsewhere). With the source
  of fc48304b34, `node --test src/screen/ScreenTabHeldInputCancel.test.ts` (apps/desktop) fails the three new cases (10 pass, 3
  fail); the web case failed on fc48304b34 (popover still open) and on the first fix (menu open elsewhere collapsed the card).
- C-Gate red: the commit after 76c1cd4b85 adds a takeover during the direct key probe with CDP fallback, a late press of a
  disconnected port, and a `dispatchGuestDirectInput` admission case; on 76c1cd4b85's source they fail (20 pass, 3 fail).
- Green on the branch tip (merged with origin/goat2): `node --test 'src/**/*.test.ts'` (apps/desktop) 1350 pass, 0 fail, 6
  skipped; vitest unit `src/v1/seam/goat2/preview-sessions/` + `src/v1/seam/goat2/cua/` (apps/web) 192 pass; vitest browser
  project `src/v1/seam/goat2/preview-sessions/` 25 pass; `pnpm -r typecheck` exit 0; `cargo fmt --all --check` exit 0;
  `pnpm check:i18n` exit 0; `pnpm check:ratchets` exit 0; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- NOT RUN: live Electron run with a person pressing Escape over an expanded card and taking a tab during a slow wake;
  Windows/Linux desktop suites; full CI lane; Rust tests (no Rust change).

## Open Gaps
- P3 (A-Gate P2, not proven): keys may go through `dispatchDirectInput` before `session.send`, and `raceCdpSendWithDialog` can
  settle when a dialog opens before the underlying send does, ending the flight early. The press is noted as held at once, so
  it is released; whether the direct path keeps the order of a later release needs a direct-path deferred test.
- Other popups that are not open Base UI popups (no `data-open`) and keep focus outside themselves still lose Escape to an
  expanded card; registering them with the coordinator is the next step.
- P3 (from #4804, unmeasured): `apps/desktop/src/preview/Screencast.ts` screenshot CSS width excludes a classic scrollbar on
  Windows. Needs a Windows 125% display.
