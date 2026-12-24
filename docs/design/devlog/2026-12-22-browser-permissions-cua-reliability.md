# Browser permissions and computer use reliability (P1-06)

Pages in tabs an agent drives could take fullscreen, lock the pointer and read the clipboard through a grant a
person gave earlier. Computer use could keep typing into a covered window that had stopped reacting, wait on a hung
macOS app without limit, and trust a Windows folder that another account could swap. This change closes those gaps and
prepares the host for three driver features the pinned driver does not have.

Base: goat2 at 0d6a765007. Class C3. Two plan audits before the build found eight blockers, all resolved in the plan.

## What changed

- **Agent tabs.** Both guest permission handlers refuse fullscreen, automatic-fullscreen, pointerLock, keyboardLock and
  clipboard-read while an agent controls the tab. No prompt is shown and remembered grants are not used. After a person
  takes the tab over, it behaves like any person's tab.
- **Covered windows.** After a background write to a fully covered window, the host checks that its picture or tree
  changed. Two unchanged writes in a row refuse all input to it for 15 seconds with silent_freeze_occluded. If
  foreground control is already approved, the host raises the window once first, and the write is then reported as
  unverifiable because raising a window repaints it. CUA_SILENT_FREEZE_ESCALATION=0 turns the raise off. Batched keys
  to a covered window go one at a time so each is watched. The driver gives every element a new token when it reads a
  window, so the host moves the agent's references to the new tokens when a row is the only match in both reads. Rows
  that look alike, such as the Delete buttons of a list, stay stale.
- **macOS helper.** Each Accessibility request has a wall clock limit (1.5 s). Three stuck requests for one app, or
  sixteen in total, refuse more until they return. app.selectOption chooses a drop-down option and reads it back. It is
  refused after any other input, a person's included, until the window is observed again, and the helper checks the control's identifier,
  label and value as well as its place. In chat apps it cannot choose an option that sends.
- **Windows.** The parent of the driver's state folder is checked for other accounts' change rights and both folders are
  held until the driver answers. Settling uses the driver's own events when it offers them.
- **Driver features.** Two lanes, the shared frame file and tree differences are used only when advertised and fall back
  to the ordinary call. CUA_DRIVER_TWO_LANE=0, CUA_DRIVER_SHM_FRAMES=0 and CUA_DRIVER_AX_DSL_DIFF=0 turn each off.

## Decisions that differ from the lane's spec

- The spec's agent check stays true after a person takes over. The takeover-aware rule in Manager.ts is used instead.
- The spec did not list foreground approval among the gates for raising a window. It is required.
- A freeze needs both the picture and the tree unchanged, because a covered window can react without repainting.
- Windows has no computer use token file. The guard protects the folder with the capability manifest.
- The drop-down selector sends no keys or clicks. The spec's typed fast path and its click, Return and Escape fallbacks
  could land in another control and would pass around the host's input checks.
- Notification registration on macOS only gets the system's messaging limit, because it must stay on its own run loop.
- The host reads the shared frame file with ordinary reads and does not map it, so a bad file cannot crash the host.

## Open points

- The names and layouts of the three driver features are the host's proposal. Check them against the driver before a pin
  that turns one on (driver/window_reads.rs, live_frames/shm_ring.rs).
- Two writes that rightly change nothing in a fully covered window also start the 15 second refusal.
- If a driver's window list leaves out other apps' windows, the window does not count as covered and nothing is detected.
- Fullscreen or pointer lock that a person started stays on when they hand the tab back to the agent.
- Camera, microphone and location grants a person gave earlier still apply in agent tabs. The spec did not list them.
- A person's click or key press in an agent tab counts as theirs for up to 3 seconds, so a remembered clipboard grant
  works in that time.
- A reference without a certain match after the detector's read is refused as stale until the next observe. After a
  filtered or cut observe no reference is moved.
- When a control with an identifier is gone, stale reference recovery can still settle on the one control left with the
  same role, name and place in the tree. This rule in element_recovery.rs is older than this change, and carried
  references now use it too. Recovery should refuse when the identifier has no match.
- app.selectOption can miss a person's scroll when the agent then reads only a cached page, and a control named only by
  text beside it is found by role, place and value.
- The drop-down helper cannot cancel a menu that has not appeared yet, so a very late one can stay open. Its time limit
  starts when it takes the request, and an emergency stop does not interrupt a choice under way.
- No test drives app.selectOption against a latched window, because the test driver has no helper.
- main.swift still makes a few direct Accessibility calls for the focused secure field check, outside the new limit.

## Verification

Run on macOS (arm64). Each command exited 0.

| Check | Result |
|---|---|
| cargo test --locked -p goat2-host-cua | 1,070 passed |
| cargo test --locked -p goat2-screen-cell | 191 passed |
| cargo test --locked -p goat2-host-screen -p goat2-host-mcp-catalog -p goat2-host-skills | 995 passed |
| cargo test --locked -p goat2-engine-api --lib private_fs | 7 passed |
| node --test on BrowserPermissions, Manager, ScreenTabOps and ScreenTabSecurity | 59 passed |
| scripts/test-computer-use-helper.sh | passed, with 16 watchdog and 32 drop-down checks and 0 private symbols |
| cargo check --target x86_64-pc-windows-msvc -p goat2-engine-api --tests | passed |
| Clippy on the six touched crates, cargo fmt, layer checks, pnpm check:ratchets, pnpm -r typecheck | passed |

The tests for stale drop-downs, carried references, unbatched keys, chat sends, a person's input, kept foreground
leases and unidentified drop-downs were each run with their protection removed,
and each failed. The goat2-host-screen upload guard test needs a TMPDIR outside /var/folders on this Mac. That test and
its code are unchanged here.

## Review

A review of the first five commits found one blocker. app.selectOption could change another row's drop-down after a
scroll, because the helper found the control by role and place only. That is fixed, along with the smaller findings on
recovery proof, retired tokens, settle time, batched keys, the helper's time limit, unreadable titles and chat sends.
The rest are under Open points.

The second review found one blocker in those fixes. Carried references were paired by place when two reads looked the
same, so a list that moved could turn the reference for one row's Delete button into another's. Pairing by place is
gone, and a test replays that list. Two smaller findings are fixed too: recovery keeps the run's foreground leases on
other windows, and a person's input makes the last read too old for app.selectOption.

A last check of b5c93be2ce closed that blocker and found no new one. Its smaller findings are under Open points.

NOT RUN:

- Windows at run time: folder access rules, the parent folder guard, UI Automation settle events.
- cargo check of goat2-host-cua for Windows. ring and zstd need Windows C headers this Mac does not have.
- A live macOS app with a covered window, a hung app or a real drop-down. The tests use fake drivers and controls.
- The packaged Electron app. The permission handlers were tested with fakes.
- Two lanes, shared frames and tree differences against a real driver. The pinned driver offers none of them.
