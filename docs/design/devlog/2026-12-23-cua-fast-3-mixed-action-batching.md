# CUA fast path 3: mixed action batches and spatial relocation

## Goal

An agent sends up to 25 decided steps in one desktop app window with one call, `app.batch(steps, { settle?, observeDiff? })`,
and a grouped `Promise.all` of mixed inputs uses the same fast path. Every step is checked before the first one is sent, nothing is
ever sent twice, and a target whose label repeats is chosen by the text beside it or refused as `ambiguous_target`.

## Baseline & Audit Evidence

Baseline `3c7479401e` (2026-12-23).

- Read: `crates/goat2-host-cua/src/cua/engine/press_key_batch.rs` batches `press_key` only. Every other group goes out one driver call
  at a time from `crates/goat2-host-screen/src/screen/child/app_batch.rs`.
- Observed: the pinned driver `0.79.2-goat.4` describes `run_steps` with the step tools click, double_click, right_click, set_value,
  type_text, press_key, hotkey, scroll, drag and move_cursor. On a private X display a batch holding `invoke_menu` or `select_text` is
  refused whole: `code: invalid_batch, executed: 0, failed_step: 1`.
- Observed: each executed step reports its own `effect` (`confirmed`, `unverifiable`, ...). The baseline ignores it and answers
  `confirmed` for every step that did not fail.
- Read: the baseline maps `failed_step: n` to "steps before n ran", which is wrong for `invalid_batch` with `executed: 0`.
- Observed: a stale first step answers `code: stale_element_token` on the step without an `effect`.
- Observed (driver guide): inside `run_steps` the driver looks a stale token up again by role and label when exactly one element matches.
  A list whose other rows are gone can leave the wrong single match, so a repeated label must not go out inside `run_steps`.

## Decisions

1. **One plan, several driver calls.** All 1 to 25 steps are prepared on a scratch `BoundWindow` before anything is audited or sent.
   A run of keys goes out as one `run_steps`. Every other step goes out as a driver call of its own, in order, under the same engine lock,
   and the next step waits for its answer. The first version put clicks, values and scrolls into `run_steps` too. Review and the pinned
   driver ruled that out: `run_steps` stops only at a failure, so a click still goes out behind a value step that reported `suspected_noop`, and
   its step reports leave out the `value_readback` evidence that the same `set_value` carries alone. Observed cost of a `set_value` step on the
   private display: about 230 ms either way, so the shared call saved next to nothing.
2. **Closed allowlist:** click, right_click, type_text, set_value, press_key, scroll, invoke_menu, select_text. Never batched: secret and
   login fill, copy and paste chords or menu items, `destructive: true` and guarded shortcuts, foreground delivery, modifier clicks under a
   foreground lease, held keys, points, `verify`, and secure fields. In a `Promise.all` group such a step sends the group down the
   existing one-by-one path. In `app.batch` the security ones refuse the whole batch with nothing sent.
3. **No retries after a start.** Only when the very first step comes back `NotSent` with a stale-token code does the engine read the window
   once, relocate every element step, check all steps again and send once more. Any later stale step ends the batch.
4. **Honest verdicts.** A step's category comes from its own driver report through `driver_result`, the same reading a single call gets.
5. **Anchors.** `nearLabel` and `rowAnchor` join an app target of role, name or id. The cell sends the matching candidates inside
   `elementRef` with an empty id, so a host that does not know anchors refuses it as stale. The host picks by geometry:
   `rowAnchor` needs the control on the label's row, `nearLabel` needs the nearest control to win by at least 8.0 pt, or to be the only near
   one in the label's column. Anything else is `ambiguous_target`. An anchor given with a target is also checked during stale recovery.
6. **Settle and observe.** Settle runs in the engine after the last step. The diff read uses the ordinary `app.observe()` call right after
   the batch: folded into the last step's reply, a large tree would turn that step's receipt into `reply_too_large`.
7. `app.batch` takes elements, not points: an earlier step can move what a point showed.

## Work slices

| Slice | Files |
|---|---|
| Anchor geometry and checked relocation | `desktop/element_recovery.rs`, `engine/stale_relocation.rs` (split from `reliability.rs`) |
| Plan, dispatch, report | `engine/action_batch.rs`, `engine/action_batch/{plan,report}.rs`, `engine/batch_preflight.rs` |
| Port | `goat2-host-screen`: `app_port.rs`, `remote_app.rs`, `child/app_batch.rs`, `child/replies.rs` |
| Cell | `goat2-screen-cell`: `prelude.js`, `protocol/engine.rs` |
| Skills | `goat2-host-skills`: `computer_use.rs`, `guides.rs`, `workflows.md`, `errors.md` |

Check: `cargo test -p goat2-host-cua -p goat2-screen-cell -p goat2-host-skills -p goat2-host-screen`, clippy, fmt, discipline and ratchets.

## Audit of the plan and what changed

An independent plan review found one P0 and nine P1 points. What the code does about each:

| Point | Answer |
|---|---|
| A whole run_steps could be resent after a dead session | `gate.rs` resends run_steps only when the answer says `executed: 0` and holds no step report |
| Relocation could pick another row's control | A target whose role and name repeated is never found by name. `nearLabel` also needs the old offset from the label, within 8 pt |
| The driver's own lookup knows no anchor | Anchored and repeated targets, and targets of a read that was not whole, go out alone. An anchor on such a read is `ambiguous_target` |
| run_steps skips checks between steps | Only runs of keys use run_steps, and a key for the focus never rides behind one that names its element. Browser windows stay out. The window stack is checked for each step |
| Gates between driver calls | Plan mode, stop, lock, live control, revocations, approval, a pending driver restart and the time left are asked again before each driver call |
| Covered windows and foreground | The fast path is left before anything is sent. A step of `app.batch` never escalates and never raises its window |
| Host reads retire tokens | The window is read between two steps only when the driver did not prove a written value. References of rows that are certain follow the new tokens, and the rest of the batch is planned again |
| One 12 s limit for 25 steps | Each step has the limit of a single call. A run of keys keeps the limit it had |
| `failed_step` and `executed` | A step is `NotSent` only when the answer proves it. Missing or contradictory reports are `unknown_outcome` |
| Remote apps | `app.batch` on another machine is refused as `unsupported` before anything is sent |

A press-key group used to answer `confirmed` for a step the driver gave no effect for. It now answers `unverifiable`, as a single key press does.

## Code review

An independent review of the code found no P0 and three P1 points, all fixed with a test each:

1. `nearLabel` trusted a read whose reply was cut, so the cell could offer only the wrong control. Such a read is now `ambiguous_target`.
2. A batch went on after a step that did nothing. See decision 1. A value the driver did not prove is read back before the next step.
3. A click on a close button was `confirmed` without proof that the window closed. It is `unverifiable` now, as in a single grouped call.

Also fixed from that review: a window or group title no longer counts as a row label, the clicked table cell is cleared after a batch, a
mixed `Promise.all` group under a foreground lease goes one by one as before, and a pause in the middle of a batch is reported as a pause.

A second round found one more P1, in the read-back that fixed point 2: it moved later steps to new tokens by role, name and ancestors only, so a
Delete tied to one row could become another row's. Later steps now follow the read by the same relocation that stale recovery uses, anchor
and repeated names included, and the host refuses a step whose element that read did not place. An old value that equals the wanted one no
longer proves a later write, and a tall container beside a list no longer counts as a row.

The check of that fix found one more path to the same fault: an accessibility id that every row of a list shares matched once the other
rows were gone. A target now remembers whether its id was repeated in its own read, and such an id is never used to find it again. This
also closes the gap for stale recovery of a single call, which had it before.

The last check looked at every other way a step could reach a look-alike and found one: after input to a fully covered window the host reads
the tree and gives the rows it kept new tokens, and an anchor was then judged on those old rows. Such rows are marked now, and an anchor on
them is refused as stale until the next whole read. An element of a read that left rows out is no longer looked for again in a batch.

Known limit: a target without an anchor follows the one control that looks the same when it was the only one of its kind in both reads, as
stale recovery always did. After a filtered or cut read a dropped value stays `unverifiable` and the batch goes on, as single calls do. The
guide asks for a whole read before a batch and tells agents to use `rowAnchor` when an earlier step can change the list.

The closing review of `a7d637e9d3` is a pass with no P0 and no P1. After it only this entry and one guide sentence changed.

`goat2` was merged in once afterwards, because it had conflicts. `app.batch` now settles through the engine's own wait after an input, which can
use the driver's window events, and reports it in the same shape as `waitForSettle`. The full contract text of both changes was over its size
cap, so lines that repeated each other were shortened.

## Verification

Run on Linux at `ae0f57eb00`. Only this section changed after it.

- `goat2-screen-cell`, `goat2-host-skills` and `goat2-host-mcp-catalog`: all tests pass.
- `goat2-host-cua`: 1127 pass, 1 fails. `an_explicit_settle_runs_in_the_helper_and_keeps_the_agents_references` came with `goat2` and fails the same
  way there on Linux: it expects an argument that is only sent on macOS.
- `goat2-host-mcp`: 378 pass, 3 fail. The same three upload-guard tests failed with this crate at `3c7479401e`, for a reason outside this change.
- `goat2-host-screen`: 1050 pass, 1 fails. `a_function_wait_is_read_only_bounded_and_masked` failed the same way with this crate at `3c7479401e`.
- Clippy with `-D warnings` on these six crates, fmt, discipline, all ratchets, secret access, crate layers and the contracts typecheck are clean.
- NOT RUN: this code against a live app on macOS, Windows or a Linux desktop, workspace-wide tests and clippy, the `packages/contracts` tests, and CI.
