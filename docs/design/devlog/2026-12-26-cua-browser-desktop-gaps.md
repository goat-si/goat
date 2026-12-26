# Browser and desktop refusals that name the real next step

## Goal

Five agent-facing answers were wrong or sent the agent in a circle. Each one now says what happened and what to do
next: app.selectOption, background_unavailable, screen.openTab on a page that does not load, tab.upload outside the
upload folders, and tab.dialog without an open dialog. A sixth fix was added later: a click on a control of an
attached sheet that reaches beyond its window was refused as not visible.

## Baseline & Audit Evidence

Planned at goat2 daf46af20b, built on 23ba655665, driver pin a86bf441 (0.79.2-goat.4). The symptoms were reported by the coordinating thread
from live runs. The causes below are read from code at the base.

1. **selectOption.** `engine/dropdown_select.rs` refuses with "needs the macOS computer use helper" whenever the
   driver's greeting lacks `dropdownSelect`. The engine starts the driver through the helper's `--mcp` mode, and that
   greeting (`McpRelay.swift`) does not list the feature. Only the service mode greeting in `main.swift` does. The
   shared helper service that would answer the request is registered only by `open_agent_session`, which only tests
   reach. The refusal is therefore returned on a Mac with the helper running.
2. **background_unavailable.** The host does not refuse a right click or a menu command itself. The driver does:
   `right_click.rs:477` and `:767` through `menu_raise.rs:148` (a context menu would raise the window), and
   `invoke_menu.rs:1161` (the item is disabled while the app is in the background). The host guidance in
   `refusal_routing.rs` then suggests `menu()` again and never names `bringToFront()`. The playbook it links repeats
   that.
3. **openTab.** `AutomationTabReadiness.ts:108` counts `LoadFailed` as ready, so `ScreenRelay.ts` answers confirmed.
   The headless browser closes the tab and answers `unknown lost_channel`, which tells the agent to observe a closed
   tab.
4. **Upload.** `upload_guard.rs` `is_too_broad_root` never accepts the home folder, its parents or personal folders as
   an upload root. That is intended and covered by tests. The refusal does not say so.
5. **dialog.** `AutomationPorts.ts:741` and `direct_cdp/ops_extra.rs` answer `unavailable`, and `tabs/args.rs` turns
   that into advice to open the GOAT desktop app.

## Plan

Class C3: host crates, the desktop app and agent guides. The security check for uploads must not change.

1. **selectOption.** Code stays `unsupported`. The message depends on the system and on whether a helper runs: not
   macOS, macOS where this session runs without the helper, or a helper that does not offer it in this session. The
   next step is setValue, then clicking the control and its option. Only the refusal closure in `dropdown_select.rs`
   changes.
2. **background_unavailable** gets its own arm in `pass_through_guidance`; the other codes of the shared arm keep
   their text. It says not to repeat the refused step from the background, menu and right click included. An open file
   panel or sheet comes first, because bringToFront cannot make the parent window key while one is open. After that
   come another control, or bringToFront, one retry and endForeground. The circle ends there: a menu command still
   refused with the app in front is switched off, so the agent sets up the selection or mode it needs or uses the
   window's own control. That matches the menu_item_disabled guidance. The host's nextCall stays observe, and a read
   the driver names still wins. The sentence in `multi-window-appkit.md` that offers a menu command as a way out is
   corrected.
3. **openTab.**
   - Desktop, plain tab: `finalizeAgentTabOpen` reads the state right after its wait for the first commit.
     `LoadFailed` closes the tab and answers `unknown navigation_failed`. A page that committed first and failed later
     keeps its tab: `TabLife.ts` marks such a failure `committed`, in plain and profile tabs. A crashed renderer
     (`RENDERER_GONE_CODE`) keeps its own recovery.
   - Desktop, profile tab: `landAgentTabInProfile` reads the state in its `catch`, before it closes the tab, and gives
     the same answer. `expired` stays for `DispatchExpiredError` only. Any other rejection came after the load was
     sent, so it answers `unknown lost_channel`.
   - Desktop, code -20 (GOAT's own rules cancelled the load or a redirect): `unknown navigation_blocked`.
   - The ledger keeps these reasons, so a repeated request id hears the same answer and opens nothing.
   - Headless: `open_navigate` answers `unknown navigation_failed` when Chromium names a load error. `ERR_ABORTED` and
     `isDownload` stay `lost_channel` with the halt, because the server answered and a download may have started. A
     blocked load stays `params_not_allowed`.
   - Host: the errors `navigation_failed` and `navigation_blocked` say that the page did not load and that the new tab
     was closed. They carry `effectStarted: true`, because a request may have reached a server, no `possibleCommit`,
     and do not halt the cell, because no tab is left. A cell can so wait for a development server. The blocked one
     says not to retry or look for another address. The engine record in `engines/port.rs` names the reason too.
   - The wire kind is `unknown` because a desktop refusal always means nothing was sent.
4. **Upload.** The guard's decision does not change. After it refused a path, a check of the path text alone tells
   whether the path is outside every upload folder. Only then the code is `upload_path_not_allowed`, with the folder
   rule and the home folder case spelled out. Empty, overlong, relative and `..` paths, control characters and secret
   names are sorted out first and keep `invalid_argument`, as do links below an upload folder, so nothing new is said
   about which files exist. A path that reaches the folder through a link above it counts as outside, and the answer
   says to pass the real path. The next step is to ask the person to open the thread on the project folder that holds
   the file, or to upload it themselves. It never suggests a copy or a link and prints no root path.
5. **dialog.** New refusal reason `no_open_dialog` on the desktop and in the headless browser, with its own message
   and next step, which also says that an alert may have been accepted already. A dialog that closes just before the
   headless answer ("No dialog is showing") gets the same reason and its stale record is dropped. `unavailable` keeps
   its advice for a browser that is really not reachable.

The new reasons are strings in open wire enums, so an older host reads them with its general text. `errors.md` lists
the new codes and says that the navigation ones are the exception to "the call sent nothing".

Tests first, each failing before its fix: `dropdown_select.rs` and `dropdown_select_tests.rs`,
`refusal_routing_tests.rs`, `AutomationFailedOpen.test.ts` and `AutomationProfileOpenFast.test.ts` (plain, profile,
blocked, crashed, cut off, replay), `Manager.guestEvents.test.ts` (the mark of a page that was cut off),
`BrowserP0Fixes.test.ts` and `AutomationPortsObserve.test.ts` (missing dialog), `ops_nav_tests.rs`,
`contract_tests.rs` (load error, abort, download, missing dialog), `tabs/tests.rs`, `upload_guard_tests.rs` (home as
workspace stays refused).

Checks: cargo test, Clippy and fmt for goat2-host-cua, goat2-host-screen and goat2-host-skills, the desktop tests and
typecheck, `pnpm check:ratchets`.

## Added after the plan audit: controls of an attached sheet

Asked for by the coordinating thread on 2026-12-26. `desktop/frames.rs` gives every element its top-level window, and
`has_visible_click_bounds` in `guards.rs` refuses a click on an element outside it. A Save sheet can be wider than its
document window, so its Save button was refused with `no_visible_click_bounds`.

- `Placed` has a new field `sheet`, the frame of the nearest `AXSheet` around the element. Only the visible bounds
  check reads it. `window` keeps its meaning, because points, the cursor and the masks over secret fields in
  screenshots (`engine/errors_redaction.rs`) are measured from it. Putting the sheet's frame there would move those
  masks.
- A control is visible when it touches the window or the sheet, so nothing that passed before is refused now. An open
  list of the sheet can reach beyond the sheet, over the window.
- `observe_scope` in `observe_read.rs` is unchanged. It says "sheet ... of window ..." when the read followed a
  separate sheet window. A read of the parent window that contains the sheet covers the whole window, so "window" is
  right there.

## Proof

On macOS (arm64), on the tree with the review fixes unless a line says otherwise. Every new test was run before its
fix and failed for the reason it names, except the one for the engine record in `engines/port_tests.rs`, which was
written with its fix.

- cargo test: goat2-host-cua 1,237 passed, goat2-host-skills 122 passed. goat2-host-mcp-catalog and goat2-screen-cell
  passed on the first commit's tree, and the review fixes do not touch them. goat2-host-screen 1,191 passed and 1
  failed: `the_first_document_of_a_frame_is_watched_from_its_start`, which fails the same way at the base on this Mac.
- `opening_a_closed_port_fails_and_leaves_no_tab` ran against a real headless Chromium.
- Desktop tests under `src/preview` and `src/screen` (without `screen/testing`): 1,194 passed, 1 failed as at the
  base.
- The whole desktop suite at 17cf34d961: 2,738 tests, 2,726 passed, 9 skipped, 3 failed. The three (`cliShim.test.ts`,
  `updaterSecurity.test.ts` and one in `ScreenTabChromium.test.ts`) fail the same way at the base 23ba655665, run
  again there on the same Mac.
- Clippy with warnings denied for goat2-host-cua, goat2-host-screen and goat2-host-skills, cargo fmt,
  `pnpm -r typecheck`, `scripts/check-layers.py --manifests` and `pnpm check:ratchets` passed at 17cf34d961.
- NOT RUN: the packaged app, a signed helper, a real Open or Save panel, TextEdit, Preview or Finder. The six fixes
  were not tried live on macOS.
- Reported by the code reviewer, not run by the author: the real preview manager and `openAgentTab` with webview
  guests in Electron 45.7.0. A page that was cut off kept its tab and its 3,000 rows could be read, in a plain and a
  profile tab. An address whose server drops the connection answered `navigation_failed` and its tab closed once.
- NOT RUN: Windows and Linux.

## Open

- Plan audit, round 1: no P0, two P1 (the profile tab's catch, headless downloads), three P2, folded in above. Round
  2: no P0, no P1.
- Code review, round 1: no P0, one P1. A page whose connection broke off after it had arrived was closed as not
  loaded, because its status goes from `Loading` to `LoadFailed`. The reviewer saw that order of events in Electron.
  Fixed with the `committed` mark. Two P2 (paths through a link above the upload folder, open lists of a sheet) and
  two P3 (texts for apps without a menu and for browsers that leave an alert open) are fixed too.
- Code review, round 2: no P0, no P1. One P2 that is older than this change is the next point.
- A first load that GOAT stops at a redirect ends in `ERR_ABORTED`, which the desktop does not record as a failed
  load. A plain tab is then still confirmed on a blank page, and a profile tab answers `lost_channel`. The guard in
  `egressGuard.ts` reads the guest's address, which is empty on a first load, so it can stop a redirect within one
  local server too, such as `/` to `/login` (measured by the reviewer when the guest was registered before the
  redirect). It needs its own change: let the guard use the tab's authorized loopback origin, and answer
  `navigation_blocked`.
- The headless browser closes the tab of a download too, while its answer still says to observe the tab.
- The shared helper service is not started for agents, so app.selectOption, the closed menu press, app.findText and
  stage placement cannot run in a packaged app. That needs its own change with a signed helper and live checks
  (decided by the coordinating thread on 2026-12-26).
- The two driver refusals under point 2 belong to the driver.
