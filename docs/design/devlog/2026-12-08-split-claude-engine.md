# Split goat2-engine-claude engine.rs (R7-SPLIT-CLAUDE-ENGINE, PART_HOT W3)

## Goal
Split `crates/goat2-engine-claude/src/engine.rs` (4442 lines) into cohesive child modules with zero behavior change,
so every production file in the driver is under 1000 lines.

## Baseline & Audit Evidence
- Base `ce998517d2` (observed): `engine.rs` 4442 lines, of which about 2100 production and 2350 in five inline test
  modules; six child modules (`engine/inner_*.rs`, `engine/session.rs`) already existed and use `use super::*`.
- Ratchet `rust-file-lines-over-1000` at 244/244. No ratchet or allowlist names `engine.rs` by path; `engine.rs`
  has no `tracing` calls, so no log target changes with the module path (`inner_process.rs` sets its target explicitly).

## Decisions
- Lines were moved verbatim by line range (doc comments and attributes travel with their item):
  - `engine/factory.rs` (451): `ClaudeEngineOptions`, hook types, the usage cache and model routes,
    `ClaudeEngineFactory` and its `EngineFactory` impl, `instance_launch`.
  - `engine/io.rs` (257): the bounded stdout reader, `Process`, stderr drain, the stdin writer task and its types.
  - `engine/subagent_trace.rs` (182): subagent trace types and their redaction.
  - `engine/results.rs` (178): `result_outcome`, `terminal_error`, `signed_out_message`, `api_retry`.
  - `engine/requests.rs` (291): `permission_result`, `build_mcp_set_servers_payload`, MCP elicitation helpers.
  - `engine.rs` (742) keeps the module docs, constants, turn/state types, `Inner`, `ClaudeSession` and session start.
- Items that were private in `engine` are `pub(super)` in their new file (same reach: `engine` and its children),
  including the struct fields and methods other `engine` modules use; they are glob-imported back into `engine`.
  Public and crate paths are kept by `pub use` / `pub(crate) use` (`goat2_engine_claude::engine::{ClaudeEngineFactory,
  ClaudeEngineOptions, AttachmentResolver, AttachmentsDir, FrameHook, WriteHook, instance_launch, signed_out_message}`).
- The five test modules keep their names as file modules (`engine/<name>_tests.rs`), so every test path is unchanged.
  `engine/external_mcp_tests.rs` is 1055 lines; test files are outside the production ratchet.
- Ratchet `rust-file-lines-over-1000` lowered 244 -> 243.
- Two pre-existing test sleeps that moved into `engine/external_mcp_tests.rs` carry
  `discipline-allow: test-fixed-sleep` comments (the diff-scoped check sees moved lines as added); one is a trailing
  Python `#` comment inside the fake CLI script (a bounded gate poll), with no runtime effect.
- Known limit of "zero observable change": `std::any::type_name` and symbol paths of the moved public types now
  name the `engine::factory` module; their public paths are unchanged.

## Verification Proofs
- `cargo test -p goat2-engine-claude -- --list`: 251 tests before and after, sorted lists identical.
- Line-multiset comparison of the original file against `engine.rs` plus the new files (whitespace and `pub(super)`
  normalized): residual is only `mod`/`use` lines, module headers, removed `mod {}` wrappers and rustfmt rewraps;
  string-literal continuation lines in the tests are byte-identical.
- `cargo fmt --check` -> exit 0; `cargo clippy -p goat2-engine-claude -p goat2-host --all-targets -- -D warnings` -> exit 0;
  `cargo test -p goat2-engine-claude` -> 250 passed, 0 failed, 1 ignored; `pnpm run check:ratchets` -> exit 0
  (`rust-file-lines-over-1000` 243/243); `node scripts/check-discipline.ts` -> 0 findings.

- Independent review (Codex gpt-6.1-terra, xhigh): VERDICT PASS, no P0/P1; two P3s (type_name note, devlog line count) folded in here.

NOT RUN: Linux and Windows builds of the crate (macOS only); `cargo test --workspace`.
