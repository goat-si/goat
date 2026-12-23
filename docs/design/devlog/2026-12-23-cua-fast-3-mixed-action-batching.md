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
