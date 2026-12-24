# Desktop notification status, background presses, phased updates, license notices, Keep on Top (P2-03)

## Goal

Settings says what macOS really allows GOAT to show. A press meant for another window never reaches a page behind it. A stable
version can reach desktops step by step. Every package of a release carries one file with all third-party licenses. A thread
window can float above other apps when the person asks for it.

Work class C3. Branch `goat/af25e8ce` into `goat2`. No ratchet or bundle cap is raised.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `a0ded6bad10` (2026-12-25). Read in the code:

- `desktopNotificationStatus.ts` answered `unknown` for macOS without asking anything.
- Update feeds had no way to hold a version back from some machines.
- Release packages shipped `LICENSE` and `NOTICE`. The web app listed its own npm packages. No file listed the Rust crates or Go modules.
- The helper hid a resting cursor after a fixed 2 s.

An independent plan audit (Opus 5.6, high) said GO-WITH-FIXES with 3 blocking points, all taken into the plan before code was
written: the pointer guard would have used up the echo that keeps a remote viewer in control, the notices could not be made where the plan
wanted them, and stable promotions would have had no window.

## Decisions

1. **macOS status comes from an add-on in the main process.** `UNUserNotificationCenter` answers for the process that asks, so a helper
   would read its own settings. The add-on is one Objective-C file against Node-API, built and signed with the app's other native parts. It reads and never asks.
   Off, or alerts without a banner style, reads as off. Never asked, a dev run, a refused add-on and no answer in 5 s read as unknown.
2. **Focus is read only where macOS already allows it.** GOAT does not ask for that access, so today the status says "allowed" and the
   existing text adds that a Focus can still hold banners.
3. **The pointer guard uses Electron's own events** (`before-mouse-event` and the window's key state), on macOS only. It covers browser guests,
   their popups and the document and artifact viewer. No NSEvent monitor is needed, because Electron hands over each event before the page
   sees it. A dropped press takes its release with it, a delivered press always gets its release. Scrolling and moving
   pass, as macOS scrolls windows in the background on purpose. The agent's input and a person on another machine are marked while their input goes out and always pass.
4. **A rollout window is `{ from, until }` in the signed feed.** A machine's place is a hash of a random seed kept beside its update files and the
   version. The seed is never sent. If it cannot be stored, a hash of the host name and home folder replaces it. A malformed window fails the check on both sides.
   At most 30 days, and never past the feed's expiry. Only stable versions use it, a rollback never does.
5. **The notices are made once per release** and downloaded by each packaging job. A crate without a license file gets the text of its
   declared license. The updater and the installers do not ask for the file, so old archives and old hosts keep working.
6. **Keep on Top is a checkbox for one thread window**, off for every new window and never saved. macOS has it in the Window menu. Windows and Linux hide
   the menu bar, so there it is in the thread window's context menu.
7. **`--rest-ms` is an operator setting**, 250 to 10000, from the host variable `GOAT2_CUA_CURSOR_REST_MS`. The app has no switch for it. Any other value keeps the 2 s.
8. Two assertions in `signpath-workflows.test.ts` named `prepare` as the only job the packaging jobs wait for. Their reason is that all
   of them run on GitHub's machines. The new job does, and the tests now check that.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/af25e8ce` | P2-03 | all five parts | see the PR (2026-12-25) |

## Verification Proofs

Filled in below as the checks run.

## Open Gaps

- The status row shows the unknown text also when macOS has never asked the person about GOAT.
- A rollout starts when the feed is assembled, so a release published much later has used up part of its window.
- An update that was downloaded but not installed is forgotten after a restart when a newer version is still held back for that
  machine. The minimum OS check does the same. It is offered again when the machine's turn comes. Until then a manual check says the app is up to date.
- Artifacts drawn inside the app's own page have no page of their own, so the guard does not see them.
- A click that another program sends to a page in a background GOAT window is dropped too.
- Wayland gives an app no way to stay on top, so the item has no effect there.
- The macOS app does not carry Chromium's own license list, which Electron ships beside its app on macOS and inside the folder on Windows and Linux.
