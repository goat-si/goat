# 2026-12-12: host-core actor.rs / commands.rs split and RULE_VISUALS_PREVIEW removal (Wave 5 PR-067)

## Scope

Part 1 file-size ratchet and Part 7 prompt diet. `crates/goat2-host-core/src/core/actor.rs` (3245 lines) and
`crates/goat2-host-core/src/core/commands.rs` (3224 lines) were two of the 111 production Rust files over 1000
lines. Base: `origin/goat2` `d640118ab93`.

## Split (structural, no behavior change)

`actor.rs` keeps the actor's state types (`Phase`, `ActiveRun`, `Session`, `Actor`, ...) and its message
partition types; free functions and the mailbox types moved to topic modules re-exported by glob at their old paths:

| Module | What moved |
|---|---|
| `actor/turn_prep.rs` | input classification, plan support, live capability mask, phone access |
| `actor/redaction.rs` | approval item and tool output redaction |
| `actor/msg.rs` | `NewInput`, `Refusal`, `Reply`, `InputAck`, `QueueEdit`, `Resolution`, `Msg` and its `Debug` |
| `actor/spawn.rs` | `msg_part` and `spawn` |
| `actor/refusals.rs` | answering refused messages, refused writes, TUI hold texts |
| `actor/writes.rs` | the log-write, queue-batch and queued-start `impl Actor` block |
| `actor/support.rs` | sign-in, memory-send, wake and start-failure helpers and constants |

`commands.rs` keeps the module list and re-exports; `commands/dedupe_cache.rs` (dedupe cache),
`commands/helpers.rs` (`Refused`, `CallerRun`, `NewThread`, remote routing, merge-back hand-off, in-flight
starts), `commands/admission.rs` (`locked_admission`), `commands/execute.rs` (`execute`, `execute_part`) and
`commands/ws_host.rs` (the `WsHost` impl) hold the rest. A trait impl cannot be split across files, so the five
longest `WsHost` method bodies (`reserve_read`, `update_client_preferences`, `register_fleet_observer`,
`fleet`, `fleet_usage`) moved verbatim into `Host` methods in `commands/ws_host_reads.rs`, which the trait
methods call.

Visibility moved with the code: an item private to `actor`/`commands` is `pub(super)` in its new module, a
`pub(super)` one is `pub(in crate::core)`, struct fields the parent's other children read became `pub(super)`,
and moved `impl` methods became `pub(super)`. Items only their own module uses stayed private. Test modules stay
declared in `actor.rs`/`commands.rs`, so their `use super::*` paths are unchanged.

## RULE_VISUALS_PREVIEW

The resident rule appended " NEVER call `html.preview` by default (opt-in verify/debug only)." whenever
`html.preview` was listed. The `html.render` guide ("Do NOT call `html.preview` unless debugging...") and the
`html.render` description ("NEVER call html.preview before normal output") already say it, so the resident copy is
removed: 65 B less in every profile (`prompt_budget.json`: codex 5111 -> 5046, claude-code-mode 5393 -> 5328,
antigravity 5325 -> 5260, bot 4957 -> 4892). The bot `SESSION_RULES` fingerprint is unchanged.

## Ratchets

- `rust-file-lines-over-1000`: 136 -> 110 (111 on the base, 109 after the split; 110 after merging `origin/goat2`,
  which added one file over 1000 lines).
- `prompt-budget`: 15206 -> 14718 (measured after the change).
- `host-core-src-lines`: 119680 -> 119752. Measured the ratchet's way (`rustProductionLineCount`), merged
  `origin/goat2` alone has 119622 lines and this branch 119752: +130. The split moves no code out of host-core. The
  lines come from each new module's doc line, `use super::*;` and blank lines, the parents' `mod`/`pub use` lines,
  the five `WsHost` delegations and `runs_off_the_command_lock`, and rustfmt rewrapping signatures that grew a
  visibility prefix. The RULE_VISUALS_PREVIEW removal takes 6 lines off.

## Proofs

- RED: on `d651aeadb3b` (tests only, before the removal) `cargo test -p goat2-host-core --lib visuals` failed:
  `assertion failed: !composed.contains("NEVER call \`html.preview\` by default")`. The file-size ceiling 110
  fails on the base (111 files).
- GREEN: see the PR for the exact-head gate lines (`cargo test -p goat2-host-core`, clippy, fmt, ratchets, layers,
  discipline).

## Merge with origin/goat2 (#5366)

`#5366` changed `locked_admission` and `execute_part` in the old `commands.rs` (`is_reserved_write`,
`unknown_write_message`, `WorkspaceCreateDirectory`/`CreateDirectory`). The merge applies those hunks in
`commands/admission.rs` and `commands/execute.rs`. With them `admission.rs` reached 1004 lines, so the
unlocked-command list moved verbatim into `commands/helpers.rs` `runs_off_the_command_lock` (926 lines left).
