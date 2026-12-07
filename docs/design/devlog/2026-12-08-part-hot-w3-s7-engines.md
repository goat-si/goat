# PART_HOT W3 slice 7: the goat2-engine-acp, goat2-engine-claude and goat2-engine-codex engine.rs splits

## Goal

`crates/goat2-engine-acp/src/engine.rs` (8,566 lines), `crates/goat2-engine-claude/src/engine.rs` (8,193) and
`crates/goat2-engine-codex/src/engine.rs` (7,241) are cut into topic modules with zero behavior change: all three
parents under 5,000 lines, every new production module under 950, `rust-file-lines-over-5000` down by exactly 3,
`rust-file-lines-over-1000` not up, tracing targets, public paths and the `cargo test -p <crate> --lib -- --list`
names of the three crates unchanged.

## Baseline & Audit Evidence

- Baseline `71ff7ddfb22` (goat2, 2026-12-07). `pnpm check:ratchets` there: `rust-file-lines-over-5000` 16/16,
  `rust-file-lines-over-1000` 243/250. Rebased onto goat2 `037d22426` (W3 slice 6, #4394, which set the ceiling to
  14 and changed none of the three crates) before delivery; observed `git diff 71ff7ddfb22 037d22426` touches only
  `scripts/ratchets.json` among this slice's paths.
- Observed: no open goat2 PR touches the three files (`gh pr list --state open` with a files filter, empty).
- Observed: no `macro_rules!`, `module_path!`, `file!`, `include!` or `#[path]` in the three files; no
  `super::`/`self::` path and no `#[allow(clippy::...)]` in the moved code. Only three `tracing::warn!` calls
  move (claude `Inner::spawn`, baseline lines 1941, 1952, 2034); acp and codex `engine.rs` have no tracing calls.
- Inferred: each file is dominated by one inherent `impl` block of a private struct (`Shared` 3,132 lines,
  `Inner` 3,039, `Actor` 4,059). Rust allows several inherent `impl` blocks of one type across modules of the
  crate, and child modules can read the parent struct's private fields, so those blocks split by method.

## Decisions

Method (the slice 2/5 pattern, `2026-12-08-part-hot-w3-s5-mcp-dispatch.md`, applied to impl members):

- Cuts fall on whole methods with their leading docs, attributes and comments (a small Rust lexer finds item and
  method boundaries). Each group of consecutive methods moves into `engine/<topic>.rs` wrapped in the original
  `impl` header line, keeping order. Leading trivia of the original `impl` goes with the first group.
- Each new file starts with one `//!` topic line and `use super::*;`. The parent declares the children with a plain
  `mod x;` where the `impl` block was. Children hold only `impl` blocks, so no re-exports are needed and every
  public path (`crate::engine::*`, the `lib.rs` `pub use engine::{...}`) is unchanged.
- Moved methods of inherent impls without visibility become `pub(super)` (visible in `engine` and its
  descendants, the same reach a private method in `engine.rs` had). `pub`/`pub(crate)` methods and the
  `impl EngineSession for ClaudeSession` trait impl are unchanged. Structs, enums, consts and free functions stay in
  the parents.
- The three moved `tracing::warn!` calls get `target: "goat2_engine_claude::engine"`, the target they had, so
  `GOAT2_LOG` filtering is unchanged. Their `module_path`, file and line metadata follow the new file.
- Inline test modules stay in the parents (all parents are under 5,000 with them), so test paths do not move.
- Ratchets: `rust-file-lines-over-5000` 14 -> 11 on the rebased base (16 -> 13 on the first base: exactly 3 down). `rust-file-lines-over-1000` unchanged (all three parents stay over
  1,000; no new file over it).

goat2-engine-codex `engine.rs` (`impl Actor`, baseline 2217-6275):

| Lines | Destination | Methods |
|---|---|---|
| 1-2216 | parent | imports, options, factory, launch, goal and redaction helpers, `CodexSession`, actor types |
| 2219-2485 | `engine/actor_loop.rs` | `run` .. `refuse_after_exit` (10) |
| 2486-3206 | `engine/actor_dispatch.rs` | `start_turn` .. `send_steer` (15) |
| 3207-3733 | `engine/actor_control.rs` | `interrupt` .. `stop_deferred_late_turns` (19) |
| 3734-4576 | `engine/actor_notifications.rs` | `on_notification` .. `emit_output` (8) |
| 4577-5197 | `engine/actor_turns.rs` | `after_quiet` .. `on_request` (13) |
| 5198-5982 | `engine/actor_internal.rs` | `on_internal` |
| 5983-6274 | `engine/actor_timers.rs` | `on_turn_start_answer` .. `exit` (4) |
| 6276-7241 | parent | free helpers, `tail_tests`, `external_mcp_tests`, `goal_mapping_tests` |

goat2-engine-claude `engine.rs` (`impl Inner` 1584-4622, `impl ClaudeSession` 4824-4964,
`impl EngineSession for ClaudeSession` 4965-5542):

| Lines | Destination | Methods |
|---|---|---|
| 1-1583 | parent | imports, readers, factory, state types, `ClaudeSession`, `start_session_parts` |
| 1586-2371 | `engine/inner_process.rs` | `launch_env` .. `close_process` (26) |
| 2372-2872 | `engine/inner_turns.rs` | `item` .. `steers_outstanding` (16) |
| 2873-3411 | `engine/inner_system.rs` | `on_system` .. `emit_delta` (9) |
| 3412-4025 | `engine/inner_messages.rs` | `on_assistant` .. `finish` (14) |
| 4026-4621 | `engine/inner_control.rs` | `on_control_request` .. `turn_active` (9) |
| 4623-4823 | parent | `result_outcome`, `permission_result` and helpers |
| 4824-5542 | `engine/session.rs` | `ClaudeSession::start_turn_with`, `impl EngineSession for ClaudeSession` |
| 5543-8193 | parent | payload/retry/elicitation helpers and the five test modules |

goat2-engine-acp `engine.rs` (`impl Shared` 1101-4232, `impl AcpEngineFactory` 6109-7209):

| Lines | Destination | Methods |
|---|---|---|
| 1-1100 | parent | imports, factory, turn/state types, `Shared`, settlement plans |
| 1103-1846 | `engine/shared_rpc.rs` | `conn` .. `on_session_update_inner` (11) |
| 1847-2475 | `engine/shared_requests.rs` | `on_request` .. `identity_notice` (7) |
| 2476-2781 | `engine/shared_questions.rs` | `request_item` .. `cancel_pending` (4) |
| 2782-3538 | `engine/shared_settle.rs` | `settle` .. `finalize_checked` (11) |
| 3539-4057 | `engine/shared_prompt.rs` | `prompt_blocks` .. `write_config` (5) |
| 4058-4231 | `engine/shared_teardown.rs` | `fail_process` .. `on_exit` (6) |
| 4233-6108 | parent | frames, `AcpSession` and its `EngineSession` impl, launch, sign-in, `impl EngineFactory` |
| 6111-6549 | `engine/factory_start.rs` | `start_acp` .. `start_inner_gated` (3) |
| 6550-7208 | `engine/factory_handshake.rs` | `handshake`, `sign_in_step` |
| 7210-8566 | parent | `external_mcp_redaction_tests`, `protocol_v2_tests` |

Result after rustfmt: parents 4,343 (acp), 4,443 (claude), 3,190 (codex); largest child
`actor_notifications.rs` 851, then `inner_process.rs` 799, `actor_internal.rs` 790, `shared_settle.rs` 766; the
smallest is `shared_teardown.rs` 179. rustfmt sorted each run of adjacent `mod` declarations alphabetically (order
of `mod` items has no effect); the token check expands them in split order.

Verification of the move: an independent token check (a scratch script, not committed) lexes the old file and the
new parent plus children into top-level items and impl members, undoes only the listed edits (`pub(super)`, added
`target:`, `mod` declarations, the `//!` line and `use super::*;`, the repeated `impl` headers) and rustfmt's
trailing commas, and requires the units to be equal token for token (comments included) with order kept inside each
file, and all string literals byte for byte.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_r3_w3_s7_engines_split` | R3-W3-S7-ENGINES | this slice | one commit on goat2 `037d22426`, delivered as a bundle (push 403) (2026-12-07) |

## Verification Proofs

Plan audit: Terra (gpt-6.1-terra xhigh), read-only, APPROVE, no P0/P1; one P2 (record the verification commands and
results here), done below. It confirmed the `pub(crate)` methods at baseline acp `engine.rs:6120`/`:6128` and the
`#[async_trait]` at claude `engine.rs:4965` must keep their visibility and travel with the trait impl; both do.

On the rebased commit (goat2 `037d22426` + this slice), Linux:

- Token check (scratch script, not committed): acp 54,947/54,947 tokens equal, 46 `pub(super)` added, 1,204 string
  literals equal; claude 50,224/50,224, 75 `pub(super)`, 3 targets, 1,497 strings equal; codex 45,102/45,102, 70
  `pub(super)`, 726 strings equal; RESULT OK for all three. Before the fix that sorts `mod` runs it reported
  DIFF at the reordered children, so it catches reordering.
- `cargo test -p goat2-engine-<crate> --lib -- --list`, sorted: acp 556, claude 97, codex 77 tests, identical to
  the lists at `71ff7ddfb22` (`cmp` equal for all three).
- `cargo test -p goat2-engine-acp -p goat2-engine-claude -p goat2-engine-codex --lib` -> 556 + 97 + 77 passed, 0
  failed, 0 ignored (plus one acp test that re-runs its own binary with a filter: 1 passed, 555 filtered out).
- `cargo clippy -p goat2-engine-acp -p goat2-engine-claude -p goat2-engine-codex --tests --no-deps -- -D warnings`
  -> exit 0.
- `cargo check --workspace --tests --locked` -> finished, no warnings or errors.
- `cargo fmt --all --check` -> ok.
- `pnpm check:ratchets` -> pass (`rust-file-lines-over-5000` 11/11, `rust-file-lines-over-1000` 243/250 unchanged).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `python3 scripts/check-layers.py --manifests` -> ok, 49 crates, 0 layer violations.
- The three crates define no Cargo features, so there is no feature build to add.

NOT RUN: full `cargo test --workspace` (only these three crates changed and the workspace compiles with tests);
macOS and Windows builds (no `cfg(windows)`/`cfg(target_os)` logic changed; the moved `cfg!` calls are unchanged
tokens).

Code review: Terra (gpt-6.1-terra xhigh) round 1 APPROVE on `809ea985e` (the same split on `71ff7ddfb22`), no
P0/P1; one P2 (this section still said pending), fixed here.

## Open Gaps

1. The tracing `module_path`, file and line metadata of the three moved claude warnings now name
   `goat2_engine_claude::engine::inner_process`; the `target` that `GOAT2_LOG` filters on is unchanged.
