# macOS computer use: file pickers, nested sheets and hidden cell waits

## Goal

In a macOS Open/Save panel and its nested Go to Folder sheet, click, text input, Return, Escape and
Open/Cancel work and answer `confirmed` when the change is proven. `bringToFront()` succeeds while such a
panel is open. No screen cell loses tens of seconds that its reply does not explain.

Work class C4: the change touches the chat send guard, action verdicts and cell scheduling.

## Baseline & Audit Evidence

Baseline `goat2` @ `f79941054c` (2026-12-26). Driver `goat-cu-src` @ `a86bf441` (0.79.2-goat.4).

Reported by the owner (KakaoTalk file picker, 2026-12-26): Return without a target answered
`refused / invalid_argument`; Return on the path field and clicks answered `unverifiable` with the sheet still
open; `bring_to_front` answered `unknown_outcome`; three cells took 73,065, 95,392 and 67,362 ms while their
actions summed to a few seconds.

Everything below is inferred from reading code. The production thread could not be read from this lane
(`capability_denied`), so no per-cell field of those three cells was seen.

Reported by the coordinator after the run finished (2026-12-26): the codes seen were `save_panel_restricted` with
`unreadable_panel_folder`, `window_not_key`, `chat_send_requires_flag`, `chat_unaddressed_refused` and
`unknown_outcome`, plus actions without an error that changed nothing. Another computer-use tool (`cua_repl`)
completed the same file selection and send. That shows the task was possible, not which of our steps was at fault.

### H1 (host) Return without a target is refused by the chat guard

`send_policy` (`crates/goat2-host-cua/src/cua/desktop/guards.rs:517`) answers `RefuseUnaddressed` for any Return
without an element in a chat app, and the caller turns it into `invalid_argument` / `chat_unaddressed_refused`
(`guards.rs:893`). The guard does not know that a file panel holds key focus. Return on the path field is then
`RefuseSend` (`guards.rs:534`) unless the caller passes `send: true`, and `send: true` rules out foreground
delivery (`desktop/input_plan.rs`, `build_forwarded_input`), so no other delivery route is left.

### H2 (host) An `unverifiable` answer is never checked against the window

`confirm_by_tree` runs only for `SuspectedNoop` (`engine/input.rs`, `desktop/tree_effect.rs`).
`expected_change_of` (`desktop/expected_change.rs`) knows Close/Done/OK/Cancel buttons and cmd+w. It has no
entry for Return, Escape, Open, Save or Go, and it proves a dismissal only by the bound window leaving
`list_windows`. A sheet that closes inside a bound window that stays open can therefore never be confirmed by
the host.

### H3 (host + driver) `bring_to_front` with a panel open

The driver requires the requested window itself to be the focused window
(`platform-macos/src/tools/bring_to_front.rs`, `exact_postcondition`; only an owned popover is excepted). With a
sheet open the app's focused window is the sheet, so the answer is an error with `status: "partial"` even when
the app came to the front. The host maps it to an ambiguous error and halts the cell. The reply already carries
`process_activated` and `observed.focused_window_id`.

### H4 (host) Time that no action accounts for

- `Supervisor` runs one screen cell at a time on the whole host (`supervisor_impl.rs:417`,
  `SCREEN_MAX_CONCURRENCY = 1`, since `fd92131873`). The wait for that lane has no limit and a cell may hold it
  for up to 120 s.
- `screen_run.rs:152` starts the cell timer before the waits, so `duration_ms` includes them.
- `waited` (`supervisor_impl.rs:406`) covers the slot only, so a lane wait is not reported at all.
- The cell wall clock starts after the wait. A default cell ends within 30 s + 2 s, so a completed 73 s cell with
  default limits spent at least 41 s outside its own run. A raised `cellWallMs` would weaken this inference.
- An observe-only cell waits like any other, which fits the 67 s cell that only listed and bound.

This is the confirmed cause for those three cells (2026-12-26, below). Child start (up to 30 s), slot wait and
`note_cell_shown` (engine lock without a limit) are also outside every action, so the fix measures each stage.

Timings sent by the coordinator (2026-12-26), in ms:

| Cell (seq) | Status | Total | Sum of its actions | Unexplained | Outside the run if the limit was 30 s + 2 s |
| --- | --- | --- | --- | --- | --- |
| 58 | failed | 3,868 | 3,447 | 421 | 0 |
| 61 | completed | 73,065 | 5,854 | 67,211 | at least 41,065 |
| 64 | failed | 95,392 | 5,079 | 90,313 | at least 63,392 |
| 67 | completed | 67,362 | 2,353 | 65,009 | at least 35,362 |

No single action was slow, so driver calls and Accessibility reads are not where the time went. `note_cell_shown` is
ruled out for seq 64, because it runs only for a completed cell. Child start alone is limited to 30 s and cannot
explain any of the three.

The lane wait was tested by prediction. From the table, each cell had to get the lane no later than its end minus
its actions, and another thread's screen cell had to end just before. The coordinator then listed the other cells;
one other thread had a cell ending before each time and running since before ours was queued, or queued right behind
it:

| Cell (seq) | Predicted lane start | Other thread's cell ended | Wait for it | Own time after it | Sum of its actions |
| --- | --- | --- | --- | --- | --- |
| 61 | 16:22:13.521Z | 16:22:10.088Z | 63,778 | 9,287 | 5,854 |
| 64 | 16:23:58.122Z | 16:23:57.111Z | 89,303 | 6,090 | 5,079 |
| 67 | 16:25:13.044Z | 16:25:13.026Z | 64,991 | 2,371 | 2,353 |

The wait explains 64 to 89 s of each cell. About 3.4 s of seq 61 and 1.0 s of seq 64 stay outside both the wait and
the actions. The cells they waited for really ran 70 to 91 s each.

### H6 (host) A successful `bring_to_front` is never confirmed

The pinned driver answers a verified activation with `status: "activated"`, `activated: true` and a `*_verified`
code, and with no `effect` (`tools/bring_to_front.rs`, `exact_result_with_space_settled`). `driver_result`
(`desktop/driver_replies/result.rs`) reads only `effect`, so the category is `unverifiable`. The foreground lease
needs `confirmed` (`engine/input.rs:396-399`), so it is not granted, and the one-time foreground retry after
`background_unavailable` never applies. The fake drivers in the tests add `effect: "confirmed"`, which hides this.
Reported seq 58 and 61 match: `bring_to_front` is `unverifiable` there, while a failed activation is an error and
shows as `unknown_outcome`, as in seq 64.

### D1 (driver) A Return that does nothing is final

`press_key_xpc.rs` tries `AXConfirm` or the default button first. When that call reports success and the sheet
stays open, `allow_noop_cancel_fallback` is true only for Escape, so Return ends as `AxSentUnverifiable` and no
key is sent. This matches the report that the sheet did not react.

### D3 (driver) A readable folder is reported as `unreadable_panel_folder`

`probe_ax_panel` (`platform-macos/src/save_panel.rs:1893`) learns the panel's folder only from `AXDocument`,
`AXURL` or `AXPath` of the panel, or from `AXURL` / `AXPath` of a control with one of seven identifiers
(`is_directory_control_identifier`, line 1855). When none is exposed, `evaluate_save_panel_guard` refuses every
action except Cancel and similar safe buttons, Escape and cmd+shift+g (line 393), so Open can never be pressed by
click or Return. Each read also has a 0.15 s limit, so a slow panel looks the same. An unreadable file name field
gets the same category (lines 437, 465, 476, 488), which hides the real reason. Which attributes a real
`NSOpenPanel` exposes is not yet observed.

### D4 (driver) `window_not_key` while a panel is active

When the panel route does not recognise the sheet hierarchy exactly (`verify_hierarchy`,
`input/xpc_sheet_key.rs`), a Command chord such as cmd+shift+g falls to the menu route, which needs the bound
window to be the app's focused and main window (`tools/press_key.rs`, `chord_in_scope`). An open sheet holds that
focus, so the answer is `window_not_key`.

### H5 (host) Two recovery hints lead back into a failure

- `window_not_key` says to call `bringToFront()` (`refusal_routing.rs:157`). With a panel open that ends in H3 and
  halts the cell.
- `unreadable_panel_folder` says to move the panel with Go to Folder (`save_panel_refusal.rs` and the
  `xpc-sheets-dialogs` playbook). Under D3 the folder stays unreadable afterwards.

### Intentional guards, not defects

`chat_send_requires_flag` and `chat_unaddressed_refused` protect against sending to another person. Both stay, with
the same scope for message fields, send buttons and the Open/Save panel. Only their guidance changes, and decision
1 turns one unaddressed Return into an addressed, checked one.

## Decisions

Revised after audit round 1 (FAIL, 6 P1, all confirmed in the source). Finding numbers are in brackets.

1. **Panel-aware Return (H1) [P2-7, P2-8].** Applies in a chat app with strict input guards on, to a bare Return
   without a target or on that same field. The host addresses it to the path field and drops the `send: true` need
   (approved by the coordinator) only if all of this holds:
   - the bound window's latest read is whole and current: same driver generation, not partial, rows not carried, no
     input to the process and no person input since;
   - exactly one element has the structured identifier `PathTextField`, is a native text field, sits under exactly
     one `AXSheet` or `GoToWindow`, and has no web area above it. An identifier found only in tree text never counts;
   - the call is not part of a batch.

   Typing the path makes the read outdated, so the agent must observe before Return. The refusal says so. This Return
   is sent in the background only: it never escalates to foreground and is never re-sent by stale-element recovery.
   Everything else keeps both chat refusals.
2. **Proof that a sheet closed (H2) [P1-2, P1-3, P2-11].** Expected for Return, Escape and the panel's own buttons on
   an element under a sheet. The host first resolves the sheet's window: one `get_window_state` of the app's focused
   sheet window that answers `sheet_of_window_id` equal to the bound window. After the input, `list_windows` for that
   pid must be complete (`enumeration_complete`), no longer hold the sheet's id and still hold the bound window, with
   no person input in between. Rows and `elements_complete` are never used as proof.
   - This runs for `unverifiable`, `partial` and `suspected_noop`. For these inputs `confirm_by_tree` is skipped,
     because it accepts any change.
   - Only sheets of the app's own process can be proven. For a panel-service sheet the driver does not name the
     window, so the verdict stays `unverifiable` until the driver patch D5.
   - A batch step keeps the driver's own verdict.
3. **`bring_to_front` behind a sheet (H3) [P1-4, P2-12].** Confirmed for a sheet of the app's own process when the
   driver says `process_activated: true` and one read of `focused_window_id` answers `sheet_of_window_id` equal to the
   bound window. `front_in_process_on_display` may be false then. A panel-service sheet stays unproven until D2, but
   the answer changes: it says the app came forward and a panel holds focus, names the panel as the next target, and
   lets the cell read again. No lease is granted without proof.
4. **Screen lanes (H4) [P1-5, P1-6, P2-9, P2-10].**
   - One lane each for desktop apps, browser tabs and phones. A phone surface driven through a Mac window counts as
     desktop. Screen and code cells both take a surface's lane at their first input there and keep it to the end.
   - Reads take no lane. `phone_emergency_stop`, `phone_release_control`, `phone_release_hid` and `end_foreground`
     take none either, so stopping and letting go never wait.
   - Each lane has a counter that rises when a holder that sent input ends. A cell remembers the counter at each read
     of a target. If it has risen when the cell takes the lane, an input that relies on that read (an element, a point
     or key focus) answers `stale_reference` with nothing sent.
   - The wait for a lane is at most 10 s and never past the cell's time. Then the input answers `screen_busy`,
     retryable, nothing sent. Two cells that want each other's lane end the same way. The wait for one of the four
     cell slots gets the same limit for screen cells, answered before any code runs.
   - Accepted cost: an input that waits longer than 10 s today, and then works, now has to be retried.
5. **Waits are reported [P2-13].** The reply carries `timing` in ms (slot, child start, lane, run, finish), which adds
   up to the total. The stored cell gets one optional field, the waiting time, through the contract and its sanitizer.
   Clients that do not know it ignore it. `note_cell_shown` waits at most 1 s.
6. **No host resend after an unproven Return.** Unchanged, and now also the rule for the driver (D1).
7. **Guidance that fits the open panel (H5) [P2-13].** As before for `window_not_key`, the chat refusals and
   `unreadable_panel_folder`, in the refusal texts, the `xpc-sheets-dialogs` playbook (its step 3 included) and
   `errors.md`, which also gets `screen_busy`. Panel guidance is given on macOS only.
8. **No host bypass of `save_panel_restricted`.** Unchanged.
9. **Read the driver's real activation proof (H6).** A `bring_to_front` reply without `effect` is `confirmed` only with
   `status: "activated"`, `activated: true` and a `bring_to_front_*_verified` code. An explicit `effect` still wins.
   This grants leases that were never granted before, which is why decision 1 is background-only.

## Driver patches to coordinate (`goat-cu-src`)

The coordinator owns these, with a pin bump after the host PR lands. The host PR does not change the pin, and host code
that reads new driver fields lands with that bump.

- D1 [P1-1]: after an `AXConfirm` without effect on Go to Folder, try one more Accessibility action bound to an element
  of that same sheet, such as `AXPress` on its own default button. Never post a second key: the check before key-down
  does not bind when the panel process handles the key, so a late first confirm lets the queued Return press Open.
- D2: report which window the focused sheet is attached to, for panel-service sheets and nested Go to Folder too, and
  do not require the bound window to be the front window of its process while such a sheet is open.
- D3: for an Open panel, check the selected item's own file URL when the folder is not exposed, with the same rules,
  and still refuse when that is unreadable. Give an unreadable file name field its own category.
- D4: answer with the attached sheet's window id and a panel-specific code when that sheet holds focus.
- D5: name the sheet's process id, window id and parent window id in every click and key reply on an attached sheet,
  also when the result is `unverifiable`.

## Test plan (each fails first on the baseline)

Fake drivers copy the pinned driver's real replies: `elements_complete: false`, no `effect` on `bring_to_front`, no
sheet parent in `list_windows`. A lane holder proves that it holds the lane before any limit is armed. Time runs on the
paused test clock, without fixed sleeps.

- Return: admitted with the full proof; refused for each missing condition of decision 1, in a batch, and on the
  Open/Save panel; never foreground, never re-sent. Existing chat guard tests pass unchanged.
- Sheet closed: confirmed for an own-process sheet; not for an open sheet, an unrelated row change on
  `suspected_noop`, an incomplete listing, a closed parent, person input, a changed generation or a panel-service sheet.
- `bring_to_front`: the real verified reply is confirmed and grants the lease; partial, failed, contradictory and
  explicit `unverifiable` replies do not; own-process sheet confirmed; panel-service sheet, foreign sheet and failed
  read not, and the cell can read again.
- Lanes: a read-only cell and a cell on another surface finish while a lane is held; an input on the held surface
  answers `screen_busy` at 10 s with nothing sent; a click from a read made before another cell's input is
  `stale_reference`; inputs on one surface never overlap, code cells included; crossed lanes both end; stop, emergency
  stop and the four release calls never wait; a full slot queue ends at its limit.
- Timing: the stages add up to the total; the contract round-trips and drops bad values.
- Guidance: each code with and without a panel in the latest read, and off macOS.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat/8d5d1390` | this lane | host fixes and tests | not pushed yet (2026-12-26) |

`cua/desk/approval.rs` and `cua/approvals.rs` belong to another lane. This lane does not edit them.

## Verification Proofs

NOT RUN: all tests; this entry is the Phase P plan.

NOT RUN: a probe of a real Open panel (D3, D4). A synthetic app with its own Open panel was started and removed on
2026-12-26. The lane machine's shell has no Accessibility permission, and its GOAT is a server-only install that
answers `computer_use_driver_missing`, so neither could read the panel.

NOT RUN: a live KakaoTalk or user-window check, excluded by the lane's safety rule.

NOT RUN: live macOS panel end-to-end. The coordinator runs it with a synthetic panel together with the driver patches
(decided 2026-12-26). This PR proves the host fixes with deterministic fake-driver tests that use the pinned driver's
real reply shapes, and its body carries this line.

## Open Gaps

- Which surface the other thread's 70 to 91 s cells used is not known. If it was the desktop, the split by surface
  would not have helped an input here: it would have answered `screen_busy` after 10 s. Reads would not have waited.
- Until the driver patches land, pressing Open can stay blocked by D3 and a Return can stay without effect by D1.
- D3 and D4 need the attributes and window list of a real panel, read from a synthetic app on a Mac that runs the
  GOAT 2 app with its driver. The same machine is needed for any end-to-end proof of decisions 1 to 3.
- `goat-cu-src` has no commit to `save_panel.rs` after `b8622a10b` (2026-12-13), which the pin already contains, so
  D3 needs new driver work and not only a newer pin.
- The wider comparison of Save panels, confirm dialogs, menus and popovers has not arrived.
