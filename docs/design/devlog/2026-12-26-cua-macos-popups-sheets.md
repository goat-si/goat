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

Revised after three audits and a confirmation round (6, 3, 1 and 2 P1, all confirmed in the source). The driver proves
what only it can see, and the host stops getting in its way.

1. **Panel-aware Return (H1).** In a chat app with strict input guards on, a bare Return without a target, or on the
   path field itself, is addressed to that field and needs no `send: true` (approved by the coordinator) when all of
   this holds:
   - the bound window's latest read is whole and current: same driver generation, not partial, rows not carried, no
     input to the process since, and no physical input since. Physical input is read as the time since the last
     hardware event (`human_input.rs` already reads it on macOS). Unknown means no;
   - exactly one structured element has the identifier `PathTextField` and is a native text field;
   - following `parent_index` from it, the nearest LISTED sheet is Go to Folder (`GoToWindow`). Outer sheets, such as the
     Save or Open panel around it, are expected. A field marked as web content, a broken chain or no listed sheet means
     no. The driver lists a sheet only when it offers an action, so a real panel may still be refused; the live check
     settles that. Tree text is never used;
   - the call is not part of a batch.

   Typing makes the read outdated, so the agent observes before Return, and the refusal says so. The key is sent in the
   background only, never escalated and never re-sent by stale-element recovery. The logic sits outside `send_policy`.
2. **A closed sheet is confirmed by the driver, not by the host (H2).** The driver patch confirms it for clicks and
   keys, panel-service sheets included. The host passes `effect: "confirmed"` through today, so it adds no proof of its
   own. Until the pin bump these answers stay `unverifiable`, and their next step says to observe the sheet.
3. **`bring_to_front` behind a panel no longer halts the cell (H3).** When the driver accepted the request but could
   not verify the window (`request_accepted: true`, a `*_unverified` code), the answer is `unverifiable`, as an ordinary
   unproven input is today, and the cell goes on. `partial` is not used, because the cell turns it into
   `unknown_outcome` and halts (`child/replies.rs:143`). The answer never says that nothing was sent, names
   `focused_window_id` when it is another window, and says a sheet or dialog may hold focus. It is a warning, because the
   cell drops an extra next step on an ordinary reply. No lease is granted.
   `confirmed` with an open sheet comes with the driver patch.
   The change is in `engine/input.rs:362-368`: such a reply is read as an answer instead of an ambiguous error, before
   the check at line 705.
4. **Screen lanes (H4).**
   - One lane each for desktop apps, browser tabs and phones, for screen and code cells alike. A cell takes a lane at
     its first input on that surface and keeps it to the end.
   - Reads take no lane. `phone_emergency_stop`, `phone_release_control`, `phone_release_hid` and `end_foreground` take
     none either.
   - The wait is at most 10 s and never past the cell's time. Then the input answers `screen_busy`, retryable, nothing
     sent. Crossed lanes end the same way. A screen cell waits at most 10 s for one of the four cell slots, then
     answers `screen_busy` before any code runs.
   - Accepted costs: an input, or a cell in a full slot queue, that waits longer than 10 s today and then works has to
     be retried. A Simulator reached both as an app and as a phone, or a browser reached both as an app and as a tab,
     sits in two lanes. The app lease and the phone's control lease still apply.
5. **Another party's input makes an app read old.** Built with counts and not with the two marks the audited plan named;
   the code review judged the change. Every input to a process gets the next number, by thread, or by "a person" for the
   live view. Every read keeps the number it was taken at: a tree with its binding and with its thread and window, a
   picture with its region. Something seen is old once somebody else's input has a higher number.
   - An element goes by its binding's tree, a window point by that and by the thread's last tree, a pixel by its own
     picture, and a key, typing, scroll or menu command without an element by the newer of tree and picture.
   - Old means `stale_reference` with nothing sent. A new `screen.app()` call, a second binding and an old picture named by
     its region change nothing about that. A query read or a further page renews nothing. The points findText returned
     count as fresh for exactly those points.
   - Check sites: `input()`, `invoke_menu`, `select_text`, `plan_batch`, `option_params` and `secret_fill.rs`. Inputs are
     counted at the common send, select option, secret fill and live view.
   - `bringToFront`, launch and release calls are always allowed.
   - Another thread's app lease already answers `app_busy` while that thread works. This rule covers the time after it.
6. **Waits are reported.** The reply carries `timing` in ms (slot, child start, lane, run, finish), which adds up to
   the total. The stored cell gets one optional field, the waiting time, through the contract and its sanitizer.
   `note_cell_shown` waits at most 1 s.
7. **No resend after an unproven Return,** in the host or the driver.
8. **Guidance that fits the open panel (H5),** for `window_not_key`, both chat refusals and every save-panel
   sub-reason, in the refusal texts, the `xpc-sheets-dialogs` playbook and `errors.md`, which also gets `screen_busy`.
   Panel guidance is macOS only. No hint to expand the sheet until the new driver is pinned: the current one refuses it.
   Added after the closing check started: `unreadable_panel_selection`, announced by the driver lane (2026-12-26). It
   means that not every item selected in an Open panel could be read, and nothing was sent. Its next step is to select
   fewer items or one file, use Go to Folder, or press Escape. The pinned driver does not send it yet; the text is a
   table entry that a unit test covers.
9. **No host bypass of `save_panel_restricted`.**
10. **Read the driver's real activation proof (H6).** A `bring_to_front` reply without `effect` is `confirmed` only with
    `status: "activated"`, `activated: true` and a `bring_to_front_*_verified` code. An explicit `effect` still wins.
11. **Open in a chat app's Open panel needs `send: true`** (approved 2026-12-26). New restriction: today
    `is_send_button` (`guards.rs`) matches only send and submit words. It covers the confirm button (`OKButton`), by click or
    key, everywhere but in a proven Save panel: a sheet whose actions the driver could not read is missing from its list,
    and its button then hangs off the window. It also covers a named open or confirm action on a file in an Open or
    unknown sheet. Cancel, navigation and ordinary alerts are not affected. Accepted costs: a Save panel the driver did not
    list needs the flag too, and `send: true` rules out foreground delivery, so this button does not get the foreground
    retry that decision 10 makes possible.

Not adopted, with the coordinator's approval: changes to `finish_cell_windows` (no production caller) and
`CALL_TIMEOUT` (not used by engine calls), `verify: true` by default, `list_tabs` retries. Splitting the engine lock is
a possible follow-up. A ceiling on driver reads was approved and then dropped here: a read that ends early counts as a
stuck driver (`readiness_wedge.rs:166`), so the next call restarts it and every thread loses its reads.

## Driver patches to coordinate (`goat-cu-src`)

The driver lane owns these, with a pin bump after the host PR lands. The host PR does not change the pin.

- D1: after an `AXConfirm` without effect on Go to Folder, one more Accessibility action bound to an element of that
  same sheet. Never a second key.
- D2: `bring_to_front` succeeds with an attached sheet in focus, panel-service and nested sheets included, names that
  sheet, and carries `effect: "confirmed"`.
- D3: resolve the panel's folder reliably, or check the file URLs of ALL selected items, again right before the press.
  Still refuse when unreadable. Give an unreadable file name field its own category.
- D4: a panel-specific code with the sheet's window id when that sheet holds focus.
- D5: confirm a closed sheet for clicks and keys, without a person's input in between, and name the sheet's process,
  window and parent window in the reply.

## Test plan (each fails first on the baseline)

Fake drivers copy the pinned driver's real replies: `elements_complete: false`, no `effect` on `bring_to_front`. A lane
holder proves that it holds the lane before any limit is armed. Time runs on the paused test clock, without fixed sleeps.

- Return: admitted for Window > Open sheet > Go to Folder > field; refused for each missing condition, physical input or
  unknown idle time included, in a batch and on the Open panel; never foreground, never re-sent. The existing chat guard
  tests pass unchanged.
- `bring_to_front`: the real verified reply is confirmed and grants the lease; an accepted but unverified one is
  `unverifiable`, the next input in the cell runs, and no lease is granted; a request the driver did not accept stays refused.
- A driver `confirmed` for a closed sheet reaches the cell as `confirmed` for click and key.
- Lanes: a read-only cell and a cell on another surface finish while a lane is held; an input on the held surface answers
  `screen_busy` at 10 s with nothing sent; inputs on one surface never overlap, code cells included; crossed lanes both
  end; stop, emergency stop and the four release calls never wait; a full slot queue ends at its limit.
- Old reads: thread B acts in the process, then thread A's click, key, typing and menu command are `stale_reference`,
  also after A's own `bringToFront`, after A binds the window again in a new cell, inside a batch, for select option and
  for secret fill. After a new tree read A's elements, keys and menus work and its old picture points do not; after a new
  picture it is the other way round for elements. A query read changes nothing. A's own input in an earlier cell and B's
  input to another process do not refuse. A person's live-view input refuses A as well.
- Timing: the stages add up; the contract round-trips and drops bad values.
- Open panel guard: click and key on Open refused without the flag and sent with it; Save, Cancel and other apps not
  affected.
- Guidance: each code with and without a panel in the latest read, and off macOS.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat/8d5d1390` | this lane | host fixes and tests | in review (2026-12-26) |

`cua/desk/approval.rs` and `cua/approvals.rs` belong to another lane. This lane does not edit them.

## Verification Proofs

Plan audit: FAIL (6 P1), FAIL (3 P1), FAIL (1 P1), FAIL (2 P1), then PASS on `a6b900a186`. Code review: FAIL (1 P1, Open
unguarded when its sheet is not listed), then PASS on `dd1da92bc5` with 0 P0 and 0 P1. All by an independent Opus 5.6
reviewer at high effort, reading only.

Each behavior had a test that failed first. The reported errors were reproduced as they were seen: Return without a
target refused with `invalid_argument`, `bringToFront` behind a sheet ending the cell with `unknown_outcome`, and a cell
that only lists apps waiting for another thread's input.

Two `goat2-host-screen` tests fail on the lane machine three times out of three on the untouched base `f79941054c` as well:
`resolve_thread_upload_roots_allows_workspace_scratch_and_downloads_and_blocks_personal_and_sibling` and
`the_first_document_of_a_frame_is_watched_from_its_start`.

After merging `goat2` @ `15b46e72cf`: `goat2-host-cua` 1254 passed, `goat2-host-screen` 1193 passed and the two known
failures, `goat2-screen-cell` 225, `goat2-host-skills` 122. Format, Clippy, ratchets, parity, discipline and layers pass.
One `goat2-host-cua` test failed once in a full run. Its name was not captured, and it did not come back in 11 more runs.

NOT RUN: a probe of a real Open panel (D3, D4). A synthetic app with its own Open panel was started and removed on
2026-12-26. The lane machine's shell has no Accessibility permission, and its GOAT is a server-only install that
answers `computer_use_driver_missing`, so neither could read the panel.

NOT RUN: a live KakaoTalk or user-window check, excluded by the lane's safety rule.

NOT RUN: live macOS panel end-to-end. The coordinator runs it with a synthetic panel together with the driver patches
(decided 2026-12-26). This PR proves the host fixes with deterministic fake-driver tests that use the pinned driver's
real reply shapes, and its body carries this line.

## Open Gaps

- A file row in an Open panel whose sheet the driver did not list: its named open action is not guarded, because it looks
  like the same action in the chat list.
- An input to a remote computer's app or phone takes the lane of the computer the cell runs on. The other computer has
  no lane for it, as before.
- The packaged app does not open the helper's agent session yet, so select option, closed menu press and findText do not
  reach these checks there until that is wired (separate lane, 2026-12-26).
- For the pin bump: the next driver never posts a raw Return to the Go to Folder sheet. When the sheet offers no element
  to act on, it refuses Return with nothing sent (driver lane, 2026-12-26). Its text should say to set the path on
  `PathTextField` and press Return on that element, or to press Escape. The code name is not known yet; until then the
  generic refusal text applies.
- Which surface the other thread's 70 to 91 s cells used is not known. If it was the desktop, the split by surface
  would not have helped an input here: it would have answered `screen_busy` after 10 s. Reads would not have waited.
- Until the driver patches land, pressing Open can stay blocked by D3 and a Return can stay without effect by D1.
- D3 and D4 need the attributes and window list of a real panel, read from a synthetic app on a Mac that runs the
  GOAT 2 app with its driver. The same machine is needed for any end-to-end proof of decisions 1 to 3.
- `goat-cu-src` has no commit to `save_panel.rs` after `b8622a10b` (2026-12-13), which the pin already contains, so
  D3 needs new driver work and not only a newer pin.
- The wider comparison of Save panels, confirm dialogs, menus and popovers has not arrived.
