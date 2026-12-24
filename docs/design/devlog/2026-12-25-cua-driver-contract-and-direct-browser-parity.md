# Computer use driver contract and direct browser parity (P1-08, lane W2-L2)

Base: `9c54699583` (`goat2`). Class C3. Loop: Plan, independent audit, Build, Check, independent review. The loop's own
command line tool is not installed on the lane machine, so this file is the record of its phases.

## What the released driver does

The pinned driver (0.79.2-goat.4, archive hash and attestation checked by `scripts/fetch-cua-driver.sh`) was run on Linux
x86_64 as `serve --embedded` against a real browser window under a private Xvfb and D-Bus session.

- The `metadata` answer has no `capabilities` field. There is no second socket and no frame file. The strings
  `two_lane`, `shm_ring`, `frame_transport` and `GOATSHM1` are not in the binary.
- The tree difference exists under other names than the host guessed. `get_window_state` takes
  `diff_from_snapshot_id`. It answers with `diff {base_snapshot_id, snapshot_id, chain_depth, unchanged_count, ops,
  rendered}`, or with `diff_fallback_reason` (seen: `unknown_base`, `parent_reorder`, `max_chain_depth`).
- `ops` are `update`, `add` and `remove`, each with `depth` and `line`. The chain depth goes up to 3.
- The answer always holds the whole new tree as well. An `add` has no position, so the operations can be checked
  against a tree but cannot rebuild one.

So the host's `ax_dsl_diff` / `since_snapshot_id` request could never have been answered by any driver.

## What changed

### Driver contracts (`crates/goat2-host-cua`)

- `driver/tree_diff.rs` is the released difference contract. The capability `ax_dsl_diff` is true when the driver advertises
  `diff_from_snapshot_id`. A driver without it no longer gets the parameter, because its schema refuses unknown keys and the
  whole read would fail. A difference that does not fit the tree it came with is taken out. The text of a removed line
  cannot be checked, as the new tree does not have it. Both leave the whole tree and a
  reason (`unsupported_driver`, `unverified`). The guessed request, its kept trees and its hash are gone.
- The control socket (`two_lane/1`) and the frame file (`shm_ring_8mib/1`) are written down as contracts: who writes what, in
  which order, the byte layout, the limits and the way back to the ordinary call. **No released driver has either, so both
  stay off with every driver the host pins.** What is tested is the host's side, against a reference writer.
- The read path no longer probes the driver's tools for a plain read.

### Direct browser (`crates/goat2-host-screen/src/direct_cdp`)

- `Runtime.enable` goes out when `logs` or `analyze` first asks, for the tab and its child frames, with one 2 s limit. V8
  replays the document's earlier messages. They keep the time the page logged them, and a reattached session repeats
  nothing. An attached Chrome tab still never gets it.
- Masking of those earlier messages: a script in the isolated world keeps every value the document's sensitive fields held,
  by the same rule as the reader. It looks on events, on new elements and every 100 ms. Without a change it reads the whole document at
  most 2 % of the time. Reads take from an allowance of at most 50 ms that grows with 10 % of the time. When it is used up, the
  messages from before the next full read count as not covered. A message whose script context is gone is withheld too, as
  nobody can tell which frame it came from. A message its history does not cover is withheld and counted in `dropped`. So is a child frame's request
  whose document is not known once the script contexts are, and a message of a frame that was closed to agents under an
  earlier address.
- `evaluate` told a parse error from a throw by a stack V8 only reports while Runtime is on. It now uses the frames in the
  error's description, and first checks that errors on the page show frames. If they do not, the outcome stays unknown. An
  existing test caught this.
- Screenshots: a capture that found the page moving is tried again for up to 2.5 s while the page is frozen. No mask rule
  changed.
- `--headless=new` and three switches that keep tabs behind another one painting. A headless page that loads behind another
  tab never painted. It was refused with `unpainted_tab`, and a capture of it did not answer at all. It is now brought
  to the front until it has painted once.

### Uploads, live input, Linux, CI

- `screen/upload_guard_dir.rs`: a directory is staged whole or not at all. Limits as on the desktop (1,000 files, 4,000
  entries, 16 levels, 100 MiB) and 1 GiB for all staged directories of the process. Names come from a listing, but each
  file is opened from the upload root without following a link in any part of its path. A name that would have to be changed
  is refused.
- One directory goes only to a `webkitdirectory` input, and such an input takes only a directory, on all three ways to a file
  input. The desktop had this rule. Its directory upload could not be reached before, because the host refused directories.
- `AutomationLiveControl.ts`: keys, text and releases go through `dispatchDirectInput`. When the page refuses them, nothing is
  sent through CDP instead. Control is checked again right before every input goes out.
- GNOME 50 or newer on pure Wayland is blocked only while `winrects@cua` is in an extension folder of the user or the
  system, or when that cannot be checked, with the step to take. Without it the driver's Wayland backend is turned on
  and the session reads `limited`. The driver's own notes describe this mode.
- Both macOS jobs of `ci.yml` run `scripts/test-computer-use-helper.sh`, also after a Clippy failure.

## Measurements

Screenshots of pages that change by themselves, 20 tries each, Chrome 157 on Linux:

| Page | Base | Now |
|---|---|---|
| counter, rows, moving element, animation, scrolling by script, SVG animation, running text, new images, inner scroller | 20 each | 20 each |
| smooth scroll that is still running | 3 | 20 |

The desktop's gap (#7261) hardly existed here: page scripts are off during a direct capture. That is why the desktop's
rules for judging changes were not copied. They would have loosened masking for no measured gain.

| Check | Base | Now |
|---|---|---|
| `goat2-host-screen` unit tests | 1141 passed | 1159 passed, 1 ignored |
| `goat2-host-cua` unit tests | not measured | 1201 passed, 10 ignored |
| Page reloaded behind another headless tab | refused, `unpainted_tab` | captured and clicked |
| New live input tests on the old code | 4 of 5 fail | 5 pass |

One existing test, `pixels_of_every_delivered_picture_click_drag_and_scroll_the_right_element`, depends on the load of the
machine. Alone it passed 11 of 11 traced runs, beside a workspace build it failed 4 of 8, always in its last case. That case spends
about 30 s of its 60 s limit on a noisy 2880x1800 picture in an unoptimized build. Every capture in it took less than 0.25 s and
none was tried again, so the new waiting is not involved. One earlier failure read `Child(Protocol)` instead of the
deadline. It did not come back in 19 traced runs and its cause is not known. The test was left as it is.

## Audit and review

- Plan audit by an independent reviewer: 0 P0, 5 P1, 7 P2, go with fixes. All P1 were taken: the origin in `frameNavigated` does not
  show a sandbox (requests are judged later, by script contexts), the history needs the reader's rule and its own limit,
  replayed messages can be older than the history, the first screenshot plan could accept changes it does not see
  (dropped after the measurement), and the GNOME backend would have stayed off.
- Code review of 5ded34b357 by an independent reviewer: 0 P0, 1 P1, 8 P2.
  - P1: an exception that a closed frame in the page's own process threw before it was removed was shown as the tab's own at the
    first read. V8 drops the script context of such a message, so it looked like the page's. Reproduced in Chrome 157 with a failing
    test (what_a_closed_frame_logged_stays_closed_after_the_frame_is_gone), then fixed: such messages are withheld and counted once.
  - All eight P2 were taken: counting of withheld lines, lines that arrive while a read settles, the cost limit of the history,
    the check of a closed parent frame, the growth of a map, two tests that could pass for the wrong reason, and the readable
    form of a tree difference, which the host now writes from the operations it checked.
- Second round, on 2214058f49: 0 P0, 0 P1, 6 P2, pass. All six were fixed in 27cf0f3846, which was not reviewed again: a line without
  a script context is withheld whatever its time, editable elements are read on their events, the reading allowance is
  capped, removed frames of child sessions are forgotten, such a line is not counted twice after a reattach, and a
  difference that is not an object is refused instead of causing a panic.
- The test counts above are from 27cf0f3846. Only this file changed after it.

## Known limits

- A value a script puts into a field, logs and takes out again within 100 ms, without any event, is not in the history. For
  editable elements and fields in shadow roots that time is a second, or 50 times the cost of a full read if that is more. The
  old way missed most of these too, as it asked for the fields after the message had arrived.
- A SyntaxError whose own `stack` the page removed before throwing it is reported as not run.
- A page whose text still streams in from the network for more than 2.5 s is refused, as before.
- The host tool's error text for a refused upload still says "regular file". It is in `screen/tabs/request_page.rs`, outside
  this lane.
- `app.observe` does not show the driver's structured difference. It reaches callers of the raw read, such as the
  `computer-use snapshot` command.

## NOT RUN

- The macOS and Windows builds, and `scripts/test-computer-use-helper.sh` itself (macOS only). The two macOS jobs run on
  `ci:macos` or a dispatch, and this lane adds no labels.
- A GNOME 50 session. The rules are tested on snapshots of its environment.
- The packaged app, and `chrome-headless-shell`, which is not on the lane machine.
- A driver with `two_lane/1` or `shm_ring_8mib/1`, as none exists.
