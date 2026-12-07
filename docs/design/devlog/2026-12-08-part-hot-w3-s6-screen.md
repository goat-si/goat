# PART_HOT W3 slice 6: the screen tabs.rs and child.rs split

## Goal

`crates/goat2-host-screen/src/screen/tabs.rs` (9,512 lines) and `child.rs` (6,947 lines) each become a
parent under 5,000 lines plus production topic modules under 950 lines, with no change in what the code does,
the same public API and the same test names. `rust-file-lines-over-5000` drops by two.

## Baseline & Audit Evidence

- Baseline goat2 `71ff7ddfb22` (2026-12-08, #4392), still the goat2 tip at commit time.
- Observed: `tabs.rs` is 4,948 production lines (1-4948) and the inline `mod tests` (4949-9512).
  `call_impl` (3183-4948) is one 1,766-line function and stays whole in the parent.
- Observed: `child.rs` is 4,075 production lines and four inline test modules: `receipt_tests`
  (4076-4116), `tests` (linux only, 4117-6052), `spawn_priority_tests` (6053-6151) and
  `site_note_delivery_tests` (6152-6947). `impl ScreenChild` (1297-3957) is one 2,661-line impl and is not cut.
- Observed: `screen::child` is `pub` (goat2-host re-exports `screen`); `screen::tabs` is private. From outside
  their files, `child::Bindings` (supervisor, tabs) and `tabs::seed_tab_for_child_test` (child tests) are
  named; every other outside name (`ScreenChild`, `CellRequest`, `ChildError`, `SecretVaultPolicy`,
  `spawn_retry`, `TabMethod`, `TabCallCtx`, `StoredTab`, `is_tab_target`, `call_with_delivery`, `call`)
  stays in its parent.
- Observed: the moved production code has no `tracing` or log calls, no `macro_rules!`, no
  `file!`/`line!`/`module_path!`/`include!` and no `crate::screen::` paths. It does have 40 `super::` paths
  (`super::site_notes`, `super::child::Bindings`, ...) that would point one module too shallow after the move.
- Observed: two moved `#[allow(clippy::too_many_arguments)]` (`mint_tab_binding`, `handle_secret_fill`);
  the three in `impl ScreenChild` do not move.

## Decisions (as built)

| New file | Baseline lines | Content | Lines |
| --- | --- | --- | --- |
| `tabs/cursor.rs` | 261-528 | tab cursor refs, viewport geometry, target points, `emit_tab_action_cursor` | 275 |
| `tabs/args.rs` | 529-858 | refusal replies, coordinate/target/drag/modifier parsers, `parse_condition` | 337 |
| `tabs/images.rs` | 859-993 | PNG/JPEG dimensions, `store_screenshot_image` | 138 |
| `tabs/relay_send.rs` | 994-1288 | `OkReply`, `send_and_unwrap`, `unwrap_tab_outcome`, bounded `listTabs`, upload roots | 298 |
| `tabs/observe_budget.rs` | 1289-1611 | observe/read limits and JSON-byte truncation | 337 |
| `tabs/observation.rs` | 1612-1619, 2119-2399 | `ObserveMeta`, `render_element_body`, `build_observation` | 292 |
| `tabs/cookie_guard.rs` | 1620-2118 | `EvalTok` tokenizer and the `document.cookie` guard | 500 |
| `tabs/binding.rs` | 2400-2584 | `ReservedSiteNote`, site note attach, `mint_tab_binding`, `seed_tab_for_child_test` | 189 |
| `tabs/secret_fill.rs` | 2585-2971 | secret error mapping, delivery receipts, `handle_secret_fill` | 391 |
| `tabs/site_note_call.rs` | 2972-3133 | `map_site_note_call_error`, `handle_site_note_call` | 174 |
| `tabs/tests.rs` | 4949-9512 | the `tests` module body, whole | 4,555 |
| `child/call_log.rs` | 37-244 | `OpenedWindowsTracker`, `record_screen_call` | 211 |
| `child/replies.rs` | 245-502 | script error classification, app/phone error serialization, app reply hoisting, batch meta | 262 |
| `child/bindings.rs` | 503-732 | `CallBudget`, `Bindings` and its stored refs | 250 |
| `child/wire.rs` | 830-971 | `send_frame`, `read_frame_cancel_safe`, `parse_goat_call` | 145 |
| `child/code_reply.rs` | 972-1149 | code tool reply budget and truncation | 181 |
| `child/write_task.rs` | 1150-1296 | `PendingWrite`, `GoatDone`, `InFlightWrite`, `spawn_write_task`, `DeliveryGuard` | 150 |
| `child/cursor_call.rs` | 3964-4075 | `cell_in_plan_mode`, `handle_cursor_call` | 115 |
| `child/receipt_tests.rs`, `tests.rs`, `spawn_priority_tests.rs`, `site_note_delivery_tests.rs` | test modules | each module body, whole | 37 / 1,929 / 92 / 791 |

- `tabs.rs` keeps the imports, constants, the stored tab and `TabMethod` types, `TabCallCtx`,
  `TabCallReply`, `call_with_delivery`, `call` and `call_impl`: 2,100 lines. `child.rs` keeps the imports,
  constants, the public types (`ChildError` ... `helper_path`), `spawn_retry` and `impl ScreenChild`: 2,830 lines.
- Cuts fall only between whole top-level items, with their docs and attributes. A lexer-aware script made the
  cut (item anchors above, then `cargo fmt`); nothing was moved by hand.
- Each topic file starts with a `//!` line and `use super::*;` (`cookie_guard.rs` needs nothing from its
  parent and has no import); the parent declares it and does `use self::<x>::*;`.
- Visibility keeps the same reach: moved private items, struct fields and inherent methods became `pub(super)`
  (visible in the parent and its children, as before); moved `pub(super)` items became
  `pub(in crate::screen)`. Enum variants and trait impls are untouched.
- Two re-exports keep outside paths: `pub(super) use self::bindings::Bindings;` in `child.rs` and
  `#[cfg(test)] pub(super) use self::binding::seed_tab_for_child_test;` in `tabs.rs`.
- The 40 `super::` paths in moved production code (and their doc links) became `crate::screen::`, the module
  they named. Test modules keep their module path (`#[cfg(..)] mod tests;` with the original attributes and
  docs), so their `super::` paths and test names are unchanged; their bodies lost one indent level (outside
  string literals) and nothing else.
- No log target changes: no moved code logs.
- The two moved `#[allow(clippy::too_many_arguments)]` got a `// discipline-allow: suppression-reason` line.
- Ratchet: `rust-file-lines-over-5000` 16 -> 14 (measured 14 on `71ff7ddfb22` plus this change).
  `rust-file-lines-over-1000` is unchanged (243/250): both parents stay above 1,000 and no new production file
  reaches it.

## Verification Proofs

On this commit over goat2 `71ff7ddfb22` (observed):

- `cargo test -p goat2-host-screen --lib -- --list` -> 281 tests before and 281 after, sorted name lists identical
  (`diff` empty).
- `cargo test -p goat2-host-screen --lib` -> 281 passed, 0 failed, 0 ignored.
- Token check (a lexer that keeps comments and literals as tokens): for each new module, its token sequence equals
  the original tokens of its line ranges in order; for each parent, its token sequence equals the original minus the
  moved lines. The only edits reversed before comparing are the visibility changes, `crate::screen::` -> `super::`,
  the added `mod`/`use` lines and re-exports, the `//!` headers, the two suppression reasons, and trailing commas
  before a closing bracket. All 22 modules and both parents match; 4,170 string literals compared byte for byte.
- `cargo check --workspace --tests --locked` -> exit 0, no warnings or errors.
- `cargo clippy -p goat2-host-screen --tests --no-deps -- -D warnings` -> clean.
- `cargo fmt --all --check` -> ok.
- `pnpm check:ratchets` (`node scripts/check-ratchets.ts`) -> pass: `rust-file-lines-over-5000` 14/14 after lowering,
  `rust-file-lines-over-1000` 243/250.
- `node scripts/check-discipline.ts 71ff7ddfb22 HEAD` -> 0 findings.
- `python3 scripts/check-layers.py --manifests` -> ok, 49 crates, 0 violations.
- Terra (gpt-6.1-terra xhigh) P/A audit, read-only: APPROVE, no findings.
- Terra (gpt-6.1-terra xhigh) code review round 1, read-only: APPROVE, no P0/P1/P2/P3. Its own fresh runs: lib tests
  281 passed, clippy clean, discipline 0 findings.

NOT RUN: `cargo test --workspace` and the full CI lanes (the change is confined to `goat2-host-screen`; its lib
tests and the workspace check cover the crate and the compilation of its reverse dependents).
NOT RUN: macOS and Windows builds (this ran on Linux, so `child/tests.rs`, which is `target_os = "linux"`, ran, while the
`cfg(windows)` code in `child.rs` did not compile here; no moved line carries a platform cfg except the test module
declarations, which kept theirs).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_r3_w3_s6_screen_split` | R3-W3-S6-SCREEN | this slice | see the PR (2026-12-08) |
