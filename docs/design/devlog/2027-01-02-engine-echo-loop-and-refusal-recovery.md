# Engine Context-Tag Echo Loop Breaker and Opt-In Policy-Refusal Staged Session Recovery

## Goal
Implement Spec L1-P1-06 (C3, UI: No):
1. Detect streaming echo loops where model output repeatedly echoes internal context tags or long identical non-fenced lines, terminate only that degenerate response while keeping the session open, strip echoed blocks prior to compaction, and guarantee zero false triggers inside CommonMark fenced code blocks.
2. Provide strictly opt-in staged recovery for mid-session `policy_refusal` failures that strips only the refused prompt/delivery and refused output while retaining executed/dispatched tool receipts as immutable non-rerun records so the thread remains usable without re-running side-effecting tools.

## Baseline & Audit Evidence
- Baseline commit: `926123a41d` (`origin/goat2`, 2027-01-02).
- Research lanes (read-only):
  - Engine streaming & compaction wiring survey across `crates/goat2-engine-*`: catalogued GOAT-injected internal context tags (`<goat_memory>`, `<recalled_memories>`, `<goat_context>`, `<goat_session_instructions>`, `<goat_skill>`, `<goat_capability_update>`, `<runtime_info>`, `<worktree_rules>`, `<remote_reports>`, `<read_skills>`, `<repository_instructions>`, `<system-reminder>`, `<system_message>`, `<user_request>`, `<additional_metadata>`, `<user_query>`, `<user_input>`, `<user_message>`) and turn-only cancellation paths (Pi `clear_queue` + `abort` in `crates/goat2-engine-sdk/src/pi/session/thinking_stop.rs`).
  - Edge-case audit (`crates/goat2-engine-acp/src/items/echo_guard.rs`, `crates/goat2-engine-api/src/lib/policy_refusal.rs`, `crates/goat2-engine-api/src/lib/empty_thinking.rs`, `crates/goat2-engine-api/src/tool_assembler.rs`): identified CommonMark fence-nesting/list-continuation hazards, chunk-split UTF-8/CRLF edge cases, and cross-turn `ToolCall`/`ToolResult` pairing invariants.

## Decisions
- **Core API placement**: Placed all core state machines and algorithms in new modules under `crates/goat2-engine-api/src/lib/` (`echo_loop.rs`, `echo_loop_fence.rs`, `refusal_recovery.rs`, plus dedicated `echo_loop_tests.rs` and `refusal_recovery_tests.rs`), re-exported from `crates/goat2-engine-api/src/lib.rs`. Avoided touching `account_signal.rs`, `crates/goat2-thread-store/src/`, `crates/goat2-host-engines/src/providers/`, and `crates/goat2-host-core/src/` (+0 net lines).
- **Minimal engine streaming wiring**: Wired `EchoLoopBreaker` and pre-compaction echo stripping into Pi's streaming translator and RPC compaction path (`crates/goat2-engine-sdk/src/pi/events.rs`, `events/translate.rs`, `failure.rs`, `session/pump.rs`, `session/thinking_stop.rs`, `session/prompt.rs`, `session/engine.rs`) using `LoopStopPolicy::ResponseOnly` so aborting an echoing response never kills a live Pi session.
- **CommonMark strictness & O(1) streaming bounds**: Built `StreamingFenceLine`, `StreamingLineFingerprint`, `PendingLongTag`, and `OpenFence { outer_quotes, list_indent, inner_quotes }` so backtick/tilde fences (including nested, quoted, list-continuation, reverse-nested, and `>64`-char fences), oversized `>8 KiB` repeated lines, and `>256B` split opening tags are all handled accurately in O(1) line memory and O(n) scan time.

## Active Branches/SHAs
| Branch | Scope | Tip SHA (date) |
|---|---|---|
| `feat/engine-echo-loop-breaker-and-refusal-recovery` | `crates/goat2-engine-api/src/lib/{echo_loop,echo_loop_fence,refusal_recovery}*.rs`, `crates/goat2-engine-api/src/lib.rs`, `crates/goat2-engine-sdk/src/pi/` | `7e5b2696ba` (2027-01-02) |

## Verification Proofs
Observed on code tip `7e5b2696ba`:
- `cargo clippy -p goat2-engine-api -p goat2-engine-sdk --all-targets -- -D warnings` -> exit 0 (0 warnings).
- `cargo test -p goat2-engine-api --lib echo_loop` -> 9 passed, 0 failed.
- `cargo test -p goat2-engine-api --lib refusal_recovery` -> 5 passed, 0 failed.
- `cargo test -p goat2-engine-sdk --lib pi::events` -> 49 passed, 0 failed.
- `cargo test -p goat2-engine-api --lib` -> 256 passed, 0 failed (observed on initial implementation; new targeted suites re-run on `7e5b2696ba`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`, exit 0.
- `pnpm check:ratchets` -> exit 0 (all ratchets PASS/LOWERABLE; observed on `01a801997d`, re-verified on final PR head).
- Independent C-Gate review (`codex/gpt-6.3-astra`, read-only across all rounds through `7e5b2696ba`) -> `PASS` (zero P0/P1 findings).
- NOT RUN: full workspace `cargo test --workspace` and POSIX-script `muse::msp_tests` / `pi::session::dialog_lifecycle_tests` on Windows host (relying on Linux/macOS CI in PR Fast Gate).

## Open Gaps
- None within Spec L1-P1-06 scope. Downstream host/store callers can adopt `PolicyRefusalRecoverySession` and `sanitize_messages_for_compaction` from `goat2-engine-api` without modifying this seam.
