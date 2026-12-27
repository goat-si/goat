# Direct CDP browser: actionability, dialogs, drag and drop, form and shadow parity (wave 3)

Base `0ce2afeb5d`. Class C4: it decides which clicks reach a page, which files a frame gets and which dialogs are
answered without asking. Everything is in `crates/goat2-host-screen/src/direct_cdp` unless a path says otherwise.

## Goal

The headless and attached-Chrome browser treats clicks, dialogs, drags and form controls the way the desktop browser
does: a covered button is refused instead of clicked through, leaving a page never hangs, an HTML5 drag drops, and
controls in shadow roots and frames work.

## What was wrong

| Area | Before | Now |
|---|---|---|
| Click on a covered target | The click went to whatever was on top and answered ok | Refused as `occluded` before the scroll, or as `scrolled_occluded` / `scrolled_not_in_viewport` after it; `timeoutMs` waits for the layer to leave (`js/center_by_id.js`, `ops_input/landing.rs`) |
| Targets in frames | Tested nowhere | Tested in the frame and in every document around it |
| `beforeunload` | The navigation waited until its deadline and ended `lost_channel` | Accepted on a headless tab the agent drives, and listed in the navigation's `acceptedDialogs`; a person's tab and an attached Chrome tab still ask |
| A dialog during a navigation | Waited until the deadline | Answers at once with `pendingDialog`; with a dialog already open nothing is sent (`dialog_open`) |
| HTML5 drag | The source's links went to the drop target | Intercepted, and dropped without files and links (`ops_input/drag.rs`) |
| `set_value` | Changed the value of buttons and checkboxes; wrote into the hidden textarea of code editors | Refused; typed as keys |
| `select`, `select_text`, checked clicks in closed shadow roots | Refused | Work for the nodes the last observation admitted |
| Checked click | ok, whatever the page did | Reads the state back, clicks once more when it did not take, and says `suspected_noop` when it still has not |
| CSS selectors | The page's own document only | Falls back to open shadow roots and same-origin frames, five levels deep |
| Upload through a button in a child frame | `unsupported_oopif_upload` | The frame's own chooser is used |

## Decisions

- **One hit test.** `js/center_by_id.js` scrolls, measures and tests in one call, so nothing moves in between. It follows
  `packages/browser-core/src/shared/clickTargetProbe.ts` and adds what an element of a closed shadow root needs.
- **Pinned bars.** A cover that is fixed or sticky at an edge and leaves the middle free does not refuse the click: the
  target is scrolled to the middle and tested again. A layer over the middle does refuse it.
- **Only clicks are tested.** Hover, typing and scrolling are not, as on the desktop: the textarea of a code editor
  always lies under the editor's own drawing.
- **A test that cannot run does not refuse.** A document around a frame that cannot be read leaves the decision to the
  frame's own test.
- **Upload triggers.** A file input laid over its styled button counts as the button, as on the desktop.
- **Custom drag types stay.** Only files and `text/uri-list` are removed: page builders pass their own types, and the
  desktop and the Chrome extension draw the line in the same place.
- **No drag without interception.** Where the browser cannot intercept, nothing is pressed (`unsupported_op`): a drag of
  its own, of selected text too, carries links and files. A frame with a process of its own needs interception on the
  tab's session as well, because the browser starts that drag from the page around the frame.
- **Choosers stay in the trigger's document.** Files go to a chooser of the exact frame the trigger is in, not of a
  sibling, even one of the same origin, and only while that frame still shows the same document.
- **Attached Chrome tabs show `beforeunload`.** The extension runs a tab's commands strictly one after the other
  (`apps/chrome-extension/src/debugger.ts` `enqueueTabOp`). An answer would wait behind the `Page.navigate` the
  question holds, could not be taken back, and might meet a later dialog. The navigation answers at once with
  `pendingDialog` instead.
- **One step for check and answer.** `call_while` (`tab.rs`) polls a call only while its condition holds, under the state
  lock: the transports queue a command during a poll and never take that lock. `beforeunload` is accepted that way,
  and the clean-up of a cancelled drag leaves the next drag's interception on that way.
- **State beside the tabs.** `TabEntry` is built field by field in files of other lanes, so intercepted drags and accepted
  dialogs live in `PageEvents` (`tab.rs`), by tab id.
- **Selectors and withheld frames.** A selector does not reach into a frame the observation withholds.

## Review

Round 1 (`gpt-6.1-terra`, xhigh) on `4fc724b28a` found 0 P0 and 2 P1, both fixed with tests that failed first: the answer
to `beforeunload` did not check again that the tab was still the agent's and the question still open, and a drag went on
when the browser refused interception. Two P2 findings are fixed as well: a drag that failed before its drop was not
cancelled, and a trigger could open a sibling frame's chooser. One P2 is declined: an upload still names
`file_access_not_enabled` after its trigger was clicked, because
`contract_tests::uploads_name_the_missing_file_access_on_every_path` requires that answer and this change did not add it.
A test written for the drag finding showed that drags in frames with their own process were not intercepted at all.

Round 2 on `b8eb57df55` confirmed those fixes and found 3 P1, each fixed with a test that failed first: control could
still change between the check and the queued `beforeunload` answer, a drag of selected text was pressed without
interception, and a chooser opened by another document in the trigger's frame was accepted.

Round 3, by a fresh reviewer on `2ee396cc5d`, found 3 P1 and 1 P2, all fixed, the P1s with tests that failed first: an answer
waiting for room in the queue to Chrome was not checked again, a drag could go on unarmed when a dialog was open while it
armed, and a cancelled drag's late clean-up could switch off the next one's interception. The P2: a drag refused after its
target was scrolled into view claimed that nothing was sent.

Round 4 on `8b526a76b7` closed those and found 1 P1 and 2 P2. The P1, the extension's queue described above, is fixed for
the host by not answering there. A cancelled drag's clean-up now still switches off sessions the next drag does not use.
The third, a waiting call dropped in `chrome_bridge/broker.rs` leaving its entry behind, is older than this change and in
a file of another lane (see Open).

Round 5 on `2fe03508d2`: 0 P0, 0 P1, 2 P2 about cancelled drags, listed under Open.

## Proof

- `cargo test -p goat2-host-screen --no-fail-fast` on `2fe03508d2`: 1289 passed, 1 failed (the test named below). Clippy with
  `-D warnings` is clean. The input, navigation and upload tests passed 3 of 3 repeat runs (47 each).
- `cargo test -p goat2-host-screen direct_cdp` on the untouched base: 363 passed, 1 failed.
  `ops_screenshot::tests::the_setting_decides_what_real_captures_hide` fails there and is unrelated.
- The 14 browser regression tests written first all failed on the base (Chrome 157, Linux).
- NOT RUN: macOS and Windows, an attached Chrome through the extension, chrome-headless-shell.

### After merging goat2 (`7444d9056c4`)

- Conflicts were in `events.rs` and `ops_input.rs`. Clicks keep the hit test here and the sensitive fields in child frames
  that #7538 opened to them. Without that second part `ops_fill_tests` fails.
- `packages/browser-core` got the copy of `fill_fields.js` that #7538 added on the Rust side only.
- `a_selector_does_not_reach_into_a_frame_an_observation_withholds` failed on Chrome 157.0.8103.50, on this branch before the merge
  too: the browser refused its `wait_for_function` as a possible side effect. The test now waits with `evaluate`.
- On `17db17d493`: `cargo test -p goat2-host-screen` 1340 passed, 0 failed, 1 ignored. Clippy with `-D warnings`, `cargo fmt`, the
  browser-core tests and `check-discipline` are clean.
- `check-ratchets` fails on `host-core-src-lines` (88062 of 88000). `crates/goat2-host-core` is the same as on goat2 here, and no
  ceiling was raised.

## Open

- `ops_input/drag.rs`: a drag cancelled before its drop can stay uncancelled in the browser when the next drag of the tab
  starts before the clean-up ran, or when the clean-up itself is cancelled before `dragCancel` was queued.
- `apps/chrome-extension/src/debugger.ts`: `Page.handleJavaScriptDialog` should skip the tab queue and name the dialog it
  answers (the extension already numbers them). Until then an attached Chrome tab cannot accept `beforeunload` by itself,
  and `tab.dialog()` waits behind a command that its dialog blocks.
- `chrome_bridge/broker.rs` `send_rpc` removes its pending entry on timeout and disconnect, but not when the call is
  dropped.
- `witness.rs` replaces `_verification` with `confirmed` when it saw any effect, so a checked click that did not take can
  read `confirmed: observed:focus_changed` next to `suspected_noop: true`. `attach_evidence` in `scripts.rs` should keep a
  `suspected_noop` verdict that is already there.
- `observe({ scope })` finds a scope in a shadow root or frame now, but its filter in `ops.rs` still looks in the page's own
  document, so it answers `unavailable` where it answered `field_mismatch`.
