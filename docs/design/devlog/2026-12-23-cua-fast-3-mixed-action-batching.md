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
   Neighbouring steps the driver can batch go out as one `run_steps`. `invoke_menu`, `select_text`, a step alone between them, and a
   step whose role and name repeat in the window go out as single driver calls, in order, under the same engine lock.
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
| run_steps skips checks between steps | A step that goes to the focus never rides behind one that names its element. Browser windows stay out. The window stack is checked for each step |
| Gates between driver calls | Plan mode, stop, lock, live control, revocations, approval, a pending driver restart and the time left are asked again before each driver call |
| Covered windows and foreground | The fast path is left before anything is sent. A step of `app.batch` never escalates and never raises its window |
| Host reads retire tokens | No tree is read between the steps of a batch |
| One 12 s limit for 25 steps | The limit grows with the steps and the text in them, inside the cell's deadline |
| `failed_step` and `executed` | A step is `NotSent` only when the answer proves it. Missing or contradictory reports are `unknown_outcome` |
| Remote apps | `app.batch` on another machine is refused as `unsupported` before anything is sent |

A press-key group used to answer `confirmed` for a step the driver gave no effect for. It now answers `unverifiable`, as a single key press does.

## Verification

- `cargo test -p goat2-host-cua`, `-p goat2-screen-cell`, `-p goat2-host-skills` and `-p goat2-host-mcp-catalog` pass, and clippy with `-D warnings` is clean.
- `goat2-host-screen`: all pass except `direct_cdp::ops_wait::function::tests::a_function_wait_is_read_only_bounded_and_masked`, which fails the
  same way with that crate at `3c7479401e` on this machine.
- Discipline reports 0 findings. The only ratchet over its limit is `host-core-src-lines`, which this change does not touch.
- NOT RUN: a live app on macOS, Windows or a real Linux desktop, workspace-wide tests and clippy, and CI.
