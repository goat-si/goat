# Browser tab hibernation and dynamic throttling (R4-BROWSER-HIBERNATE)

## Goal
Hidden Browser panel tabs stop holding renderer memory and CPU they do not need, while the active tab, every
agent-owned or agent-driven tab, and tabs playing audio, downloading, capturing, loading or in picture in picture
never sleep. A sleeping tab reads as sleeping in the tab strip and wakes at its last URL and scroll when selected.

## Baseline & Audit Evidence
Baseline `origin/goat2` c435080791 (2026-12-07). Inferred from reading code at that commit:

- The web host already keeps an LRU warm set: `apps/web/src/v1/seam/goat2/browser/browserWarmSet.ts`
  (soft cap 8, idle TTL 240 s, 60 s request grace). Protected, agent-owned, unknown-readiness and new tabs are
  always kept; the rest are kept most recent first up to the cap.
- `apps/web/src/v1/seam/goat2/browser/Goat2BrowserHost.tsx` builds the candidates and passes
  `hibernationRequested` to `HostedBrowserWebview`, which saves scroll and calls
  `apps/web/src/v1/browser/desktopTabLifetime.ts` `hibernate()`: reserve, begin cleanup, stop recording,
  finish close on the desktop. `requestWarmth()` recreates the tab with preserved zoom, mute and color scheme.
- The desktop side of that protocol is `reserveIdleTabClose` / `finishIdleTabClose` in
  `apps/desktop/src/preview/TabLife.ts`. They refuse on `tab.controller !== "none"`, audio, downloads,
  picture in picture, capture, unresponsive and loading, but never ask automation whether an agent owns the tab.
- The desktop tab store's `controller` is only ever written as `"human"` or `"none"`
  (`apps/desktop/src/preview/Input.ts`); agent ownership lives in `automation.isAgentTab`
  (`apps/desktop/src/preview/automation/AutomationPorts.ts`). So the desktop guard passes an agent tab; only the
  web window's `agentOwnedTabs` set, fed by a subscription, keeps it warm.
- `apps/desktop/src/preview/ControlSession.ts` `attachGuestLifecycle` throttles the guest and
  `setTabHidden` freezes it (`Page.setWebLifecycleState: frozen`) when the window hides or minimizes, gated on
  the same `controller` field. Automation never calls `resumeIfFrozen`; only TabLife's user-facing helpers do.
  An agent driving a tab while the person minimizes the window can therefore get a throttled, frozen page.
- Guests are throttled once at `prepareWebview` and unthrottled only for frame capture
  (`apps/desktop/src/preview/Screencast.ts` `keepFrameCaptureWebContentsUnthrottled`, restored to throttled
  when capture stops, whoever owns the tab).
- `apps/web/src/v1/seam/components/RightPanelTab.tsx` draws a sleeping tab exactly like a live one.

## Plan (revised after the plan audit, see Decisions)
D1 Desktop wakefulness. One predicate, built in `apps/desktop/src/preview/Manager.ts`:
   `mustStayAwake(tabId)` = an agent owns the tab (`automation.isAgentTab`), an agent is injecting input
   (`input.isAgentInjectingInput`), or the page has an open dialog (`tabs.hasOpenDialog`). The store-driven
   conditions (capture, audio, downloads, picture in picture, loading, a person's input) already gate freezing.
   It is read where a guest is throttled, frozen, re-throttled or closed for idleness:
   - `ControlSession.attachGuestLifecycle` `hide()` keeps such a guest unthrottled; `setTabHidden` does not
     freeze it; `recoverDetachedControlSession` restores its debugger at once instead of lazily.
   - `Screencast` capture stop does not re-throttle it; capture start resumes a frozen guest first.
   - `TabLife.registerWebview` unthrottles a new guest of such a tab (`prepareWebview` throttles every guest).
   - `Input.withAgentInputInjection` awaits a wake (unthrottle, resume if frozen) before dispatching.
   - The wake is `ControlSession.wake`: it throws when the page stays frozen, so agent input fails instead of being
     reported as sent, and a capture start fails and gives its hold back.
   New code only ever turns throttling off; turning it back on stays with `hide()` and capture stop, which
   now both skip awake tabs. So it cannot fight a capture hold, which also wants throttling off.
D2 Desktop idle-close guards: `reserveIdleTabClose` and `finishIdleTabClose` also refuse when
   `mustStayAwake(tabId)`. The finish check runs under the tab lifecycle lock directly before the store removal.
D3 Web warm set: soft cap 8 -> 6 warm guests in total. Protected, agent-owned, unknown and new tabs are always
   kept and use slots first; idle tabs fill what is left, most recent first.
D4 Web UI: the shown/requests/hibernated store moves out of Goat2BrowserHost into a small module so
   RightPanelTabs can read the sleeping set; a sleeping browser tab draws its icon muted and adds
   "Sleeping to save memory" to its tooltip and aria-description (new `rightPanel.tabSleeping` key, all locales).

Tests: ControlSession (agent tab hidden is neither throttled nor frozen and recovers eagerly); Manager/TabLife
(idle close refused for an agent-owned tab whose store controller is "none", for agent input, for an open
dialog; agent guest unthrottled at registration); Screencast (capture stop keeps an agent guest unthrottled,
capture start resumes a frozen guest); Input (wake awaited before dispatch); warm set at 6; RightPanelTab
sleeping render.

## Decisions
- Keep the existing hibernation protocol; harden and tune it instead of adding a second LRU on the desktop.
- Plan audit (gpt-6.1-terra xhigh, REVISE, 4 P1) and how each is answered:
  1. Protected tabs frozen: the shown tab is still frozen while the whole window is minimized or hidden and
     resumed on show (existing behavior, nothing is released); agent, agent-input and dialog tabs are now
     exempt, and capture start resumes a frozen guest.
  2. Ownership and input change without store emits: no emit-driven applier. Agent ownership is set before the
     guest exists and lasts until close (`claimTab` only acts on tabs the agent already owns), so registration
     covers it; agent input wakes the guest synchronously before dispatch.
  3. Capture ordering: new code never re-enables throttling, so it cannot overwrite a capture hold.
  4. Close admission: reserve adds the tab to the closing set (navigation and capture start already refuse a
     closing tab); finish re-checks every guard under the lifecycle lock immediately before removing the tab.
  Baseline correction: automation navigation resumes a frozen guest through `leaveBusyPage`; direct CDP and
  input paths did not.
- Popups adopted by an agent are separate windows outside the hidden-tab freeze path and are not changed here.
- A focus guard on the desktop is not added: a guest can hold focus only while its surface is drawn, and drawn
  surfaces are protected on the web side.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_r4_browser_hibernate | R4 lane | D1-D4 | one commit on `origin/goat2` 32706a1448 (see READY report) |

- Code review round 1 (gpt-6.1-terra xhigh): REQUEST_CHANGES, one P1: a failed resume was swallowed, so agent
  input and capture could proceed against a frozen page. Fixed with `ControlSession.wake` (throws), no catch in
  the input wake, and a capture start that rolls back its hold; rejection tests added.
- Code review round 2 (same reviewer): APPROVE, no P0/P1.

## Verification Proofs
On the branch commit with base `origin/goat2` ccec19176d, observed 2026-12-07 (the later rebase onto 32706a1448
brought only Rust, docs and ratchet-config changes; ratchets, discipline and layers were rerun there, exit 0):
- `node --test src/preview/StayAwake.test.ts` (apps/desktop) -> 9 pass, 0 fail. The first six failed 6/6 with
  the source changes stashed on the parent commit (c435080791 at the time).
- `pnpm test` (apps/desktop) -> 1150 tests, 1145 pass, 0 fail, 5 skipped (environment skips, e.g. no `dist`).
- `pnpm --filter @goat2/desktop typecheck` -> exit 0; `pnpm --filter @goat2/web typecheck` -> exit 0.
- `pnpm exec vitest run --project unit` on apps/web `src/v1/seam/goat2/browser src/v1/browser
  src/v1/seam/components src/v1/components src/v1/seam/goat2/rightPanel` -> 87 files, 540 tests pass.
- `pnpm check:ratchets` -> exit 0 (`TabLife.ts` kept at 1000 lines); `node scripts/check-discipline.ts` ->
  0 findings; `python3 scripts/check-layers.py --manifests` -> ok.
- NOT RUN: packaged app / live Electron check of sleep and wake, the Playwright and browser vitest projects, a
  memory measurement before and after the cap change, full CI.

## Open Gaps
- Memory effect of cap 6 is not measured; the next step is a packaged-app run with 10+ idle tabs comparing
  renderer process memory at cap 8 and 6.
- A non-agent tab that received agent input stays unthrottled until its next hide; agent input targets agent
  tabs in practice.
- Agent-adopted popups (separate windows) are outside the hidden-tab freeze path and unchanged.
