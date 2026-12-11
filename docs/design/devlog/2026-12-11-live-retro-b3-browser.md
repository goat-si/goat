# Live retro B3: browser reload, checked click, drag, shadow text waits, placeholder (2026-12-11)

Slice B3 of the v4.0 Wave 1 live retro (Built-in Browser), on `origin/goat2` `25770db051`, branch
`goat2_live-retro-b3-browser`.

## 1. tab.reload() left a zombie tab answering tab_closed

Cause, proven with an Electron 45.5.0 probe (a window with a `<webview>` guest, its debugger attached): a CDP
`Page.reload` sent to the guest's debugger reloads the **embedding page**. The guest webContents is destroyed
(`debugger detach: target closed`), a new guest attaches, and CDP calls on the old one answer `No target available`.
`tab.reload()` sent exactly that over the CDP lease (`ScreenTabOps.ts` reload case). TabLife then cleared the tab's
`webContentsId` and kept its last nav status, so `listTabs()` still read `loaded` while `sessionFor` found no guest and
every `observe` / `read_page` / `wait_for` answered `tab_closed`. The same probe showed `webContents.reload()` and
`reloadIgnoringCache()` keep the guest (same id, debugger attached, `Runtime.evaluate` and `DOMSnapshot` work after).

Fix: `AutomationPort.reload` (`apps/desktop/src/preview/automation/AutomationReloadAction.ts`) runs as a ledger effect
and calls the new `AutomationTabSource.reload`. Manager wires that to `TabLife.reloadAndWait`, which calls the guest's
own reload and waits, bounded, for its commit (`reloadAndWait` in `loadUrlAllowingRedirects.ts`). A committed reload
moves the surface generation on (a new document at the same URL). The remote live-view reload
(`AutomationLiveControl.ts`) takes the same path. `Page.reload` is no longer a CDP lease method
(`EFFECTING_CDP_METHODS` / `CDP_PARAM_SCHEMAS`), so nothing can send it again.

## 2. click(target, { checked }) hung to the cell deadline

The checked click read the state, retried once and read again with no budget of its own. In a real Electron 45 run the
desktop code answered a guarded checkbox (`preventDefault` on click) in 153 ms, but reported it `confirmed` on
`observed:focus_changed` with the box still unchecked. A read or lease that does not answer (modelled in the tests)
waited until the cell deadline. The live hang's exact stall point was not reproduced outside the packaged app.

Fix (`apps/desktop/src/screen/ScreenTabCheckedClick.ts`): the post-click reads and the single retry share
`CHECKED_CLICK_VERIFY_MS` (2.5 s). The retry's steps carry that budget as their deadline, so a retry that gets its lease
late sends nothing. A state read back unchanged answers `suspected_noop` with `evidence: ["observed:checked_unchanged"]`
and `{ pressed: true, checked }`. A read that does not come back in time leaves the click unverifiable. The host
(`secret_fill.rs` `classify_browser_action_outcome`) passes `suspected_noop` through for tab clicks only, with observed
evidence, so the cell reads `verdict: "suspected_noop"`.

## 3. Drag across a horizontal scroll container; shadow DOM text waits; placeholder

- Drag (`ScreenTabOps.ts` drag case): the start was resolved, then the end was scrolled into view, which moved the start
  with the list, so the press went to stale coordinates (no drag events, `ok`). The start is now read again after the
  end's scroll. When either end is out of view the drag is refused before any mouse event as `scrolled_not_in_viewport`
  (`not_in_viewport` when nothing scrolled).
- `waitFor({ text })`: the in-page wait used `body.innerText` and a light-DOM TreeWalker. A Chromium probe showed
  `innerText` leaves out shadow content, so text in open shadow roots was found only by the one `observe()` check after
  the timeout. The wait (`packages/secret-redaction/src/pageWitness.ts` and the direct-CDP copy
  `crates/goat2-host-screen/src/direct_cdp/js/page_wait.js`) now walks the composed tree. An open root replaces its
  host's children and only slotted light children count. Named controls are looked up inside open roots, the observer
  watches them, and masked or credential regions stay excluded across the shadow boundary (checked in Chromium for a
  masked host and a credential contenteditable). Closed roots stay unread.
- `observe()`: an empty, non-sensitive text-like field carries `field.placeholder` when it adds to the name. It is masked
  and capped like a name, is in `observationSlots` for the delivery check, and is dropped when it echoes a typed value.
  The host renders it as `placeholder="..."` after the name (`observation.rs`). The prompt budget is unchanged
  (15094 / 15206): only on-disk skill text changed.

## 4. Skill text

`browser/SKILL.md` (`guides.rs`): `getByRole` takes strings only, `alert()` on agent tabs is accepted at once, the
checked-click `suspected_noop` answer, the placeholder in observe text, and two-hop drags across horizontal scroll
containers. On the coordinator's request, `computer-use/SKILL.md` and `references/apps.md`: Preview PDF text is in AX
on current macOS, an empty TextEdit `AXTextArea` query falls back to a full observe and `{ id }`, formatting changes
need a readback, and window closes go in their own cell. Loopback origin pinning in `egressGuard.ts` is unchanged.

## Verification

- RED first, each failing on base code and passing after: `ScreenTabReload.test.ts` (observe after reload answered
  `tab_closed` "has no live page"), `ScreenLiveControl.test.ts` (live-view reload sent CDP `Page.reload`),
  `ScreenTabCheckedClickBound.test.ts` (4 of 4: no `suspected_noop`, and two cases still pending after 4.5 s),
  `ScreenTabDragOffscreen.test.ts` (press at stale x 900; dead drag answered ok),
  `packages/secret-redaction/test/pageWaitShadow.test.ts` (shadow text not found), host
  `checked_click_read_back_unchanged_reaches_the_cell_as_suspected_noop` (both calls `unverifiable`).
- Electron 45.5.0 probes on this Linux machine (scratch, not in the repo) proved the reload cause and fix and the shadow
  wait in real Chromium for both copies of the page wait.
- `node --test "src/**/*.test.ts"` in `apps/desktop`: 1577 pass, 5 skipped. The only failures are the four swap-helper
  cases in `src/updates/applyVerifiedUpdate.test.ts` (real `/bin/sh`), which import nothing this branch touches and
  fail the same way in the 2026-12-11 browser devlog.
- `packages/secret-redaction` vitest 517 pass. `cargo test -p goat2-host-skills` passes. `cargo test -p goat2-host-screen`
  522 pass; the 45 failures are all `direct_cdp` real-browser tests.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:parity` (0 findings), `pnpm check:i18n`,
  `node scripts/check-discipline.ts` (0 findings), `cargo fmt --all --check`: pass.
- NOT RUN: the `direct_cdp` real-browser tests (Chromium here aborts with "No usable sandbox": AppArmor restricts
  unprivileged user namespaces, and the launcher rightly never passes `--no-sandbox`); live runs in the packaged GOAT app
  on macOS.

## Review

- Round 1 (Codex `gpt-6.1-terra` high, on `6956fe0d42`): two P1s and two P2s, all fixed in `f60aee9a86`, each with a test
  that fails on the earlier code. (1) On budget timeout the checked-click retry left its lease live, so a step waiting in
  the input wake could still send its press after the answer. The retry's lease now ends on timeout (the lease refuses a
  step that has not gone out), and a step already handed to the lease counts as possibly landed (`unknown`)
  (`ScreenTabCheckedClickBound.test.ts`: a fourth mouse event reached the page before). (2) The text wait's sensitivity
  check did not climb `assignedSlot`, so light text slotted into a credential region of a shadow tree counted. That gap
  also exists for slotted text on `origin/goat2`. Both copies now climb it (`pageWaitShadow.test.ts` runs the desktop
  and direct-CDP copies; also checked in Chromium). P2: a checked click read back opposite but not retried stays
  unverified with that state (B097 navigation case), and a reload whose commit wait gives up still moves the surface
  generation on (`ScreenTabReload.test.ts`).
- Round 2 (same reviewer, on `56a8d98427`): 0 P0, 0 P1; the round-1 P1s are fixed. P2s, fixed forward: a reload
  refused before the guest reloaded (deadline passed) no longer moves the surface generation
  (`ScreenTabReload.test.ts`). Open follow-up (P2, not fixed here): when a checked-click retry is cancelled while its
  `port.cdp()` acquisition is still pending, the late acquisition can still supersede a newer lease of the next action.
  Its steps refuse to send, but closing that gap needs a cancellable lease acquisition in `AutomationPorts.cdp`.
- GOAT 1 (`916b5ccc1b2` `apps/desktop/src/preview/DesktopBrowserHost.ts:544-549`, `GuestInput.ts:408-413`) intercepted
  root CDP `Page.reload` and reloaded the guest's webContents; this branch restores that behavior by removing
  `Page.reload` from the lease.

## Coordinator checks: the five reload paths and the drag result site

- (a) `direct_cdp` `drop_tab` on detach (`events.rs`): a raw CDP probe on Chromium for Testing 159 (headless shell,
  scratch, `--no-sandbox` only for the probe) showed `Page.reload` on a flattened page session emits only
  `Target.targetInfoChanged`, and the same session evaluates afterwards. No detach, so `drop_tab` does not fire. Its
  reload already bumps `doc_generation` (`ops_nav.rs`). Not a zombie path.
- (b) Desktop surface generation on a same-URL reload: the state listener (`AutomationPorts.ts`) counted only URL
  changes. It now also counts a main-frame load that starts from a settled state at the same URL (`Loading` comes from
  `isLoadingMainFrame`, so iframes and same-document changes do not count). That covers reloads the page or the person
  starts (`ScreenTabReload.test.ts`: no bump on base).
- (c) Raw CDP `Page.reload`: removed (section 1).
- (d) Ephemeral partition loss and (e) the webview unmount: both followed from (c). An Electron 45 probe with an
  in-memory partition showed that CDP `Page.reload` reloads the embedder once, destroys the guest and loses the
  partition's cookie. `webContents.reload()` reloads the embedder 0 times, keeps the guest and keeps the cookie. No other
  path on `origin/goat2` reloads the embedder for an agent step.
- `AutomationLeaseHelpers.ts` synthetic HTML5 drag ignored the page's `{ ok: false }` (no draggable source or drop
  target at those points) and settled the step dispatched. It now reports `dropped: false`, and the drag answers
  `suspected_noop` with `observed:no_drag_target`; the host passes that through for drags. A coordinate drag whose start
  or end lies outside the viewport is refused before any mouse event (`ScreenTabDragNoTarget.test.ts`, 3 of 3 failed on
  the earlier code; host test extended).
