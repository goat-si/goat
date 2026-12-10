# OpenCode 1 session slice

The session slice starts from the OpenCode native scaffold and shared helper branch. The MCP
name guard and transport configuration mirror `apps/engine-helper/src/engines/opencode/goatMcpConfig.ts`;
attachment prompt formatting mirrors `apps/engine-helper/src/engines/opencode/attachments.ts`.
These helpers are not yet wired to a session. The entry point still refuses to start.

Verification: `cargo fmt -p goat2-engine-opencode -- --check` passed;
`python3 scripts/check-layers.py --manifests` reported 50 crates and 0 layer violations.
`cargo test -p goat2-engine-opencode` passed 41 tests, 0 failed. `cargo clippy -p
goat2-engine-opencode --all-targets -- -D warnings` failed: the unfinished scaffold has
dead-code errors, including the new unwired helpers, and existing common code has
`collapsible_if` errors in `src/common/screen_approval.rs` and `src/common/tool_images.rs`.

NOT RUN: Complete session HTTP/SSE scenario coverage, end-to-end session behavior, and the
remaining session implementation. Do not treat this slice as ready for integration.
