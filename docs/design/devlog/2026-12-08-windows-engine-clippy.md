# Windows engine Clippy

## Goal

Clear strict Windows x64 Clippy for engine-api, Claude, Codex and ACP, and run their library tests and formatting checks before sending the PR to the landing desk.

## Baseline and audit

- Base `0616ddfa3577c370505f34bcec3af3f94528c071` from `origin/goat2`. The requested Clippy command exited 101 on `x86_64-pc-windows-msvc`. It reported unused items in Unix-only paths, four bindings with Unix-only mutation, an unused Windows parameter and a constant fallback wrapped in a closure. The first rebuild also exposed unused Unix test imports in `crates/goat2-engine-acp/tests/acp_auth.rs` and `crates/goat2-engine-acp/tests/registry_agents.rs`.
- The initial baseline stopped before reaching the Codex integration-test lint. The Codex probe target is mutated only in its existing Unix block.
- Windows library runs exposed two existing Unix path assumptions. Four tests in `crates/goat2-engine-acp/src/agents/antigravity_media.rs` failed while pinning `/`. The ACP suite passed all 456 tests after switching its fixture to an absolute directory. The path assertions in `crates/goat2-engine-api/src/tool_media.rs` also needed drive-qualified Windows paths.

## Decisions

- Match imports, fixtures and fields to their Unix consumers. Keep the shared test modules and their platform-independent tests enabled on Windows.
- Preserve the Claude marker environment entry on every platform. Gate the stored copy used by Unix process cleanup.
- Keep the Unix directory modes, process-state mutation, ENOTDIR handling and signal exit-code fallback.
- Keep the same media assertions on Windows and Unix by changing the fixture paths.

## Verification

- Windows disk and development-machine preflight passed.
- `cargo clippy --locked -p goat2-engine-api -p goat2-engine-claude -p goat2-engine-codex -p goat2-engine-acp --tests --no-deps -- -D warnings` exited 0 on Windows x64.
- `cargo test --locked -p goat2-engine-api -p goat2-engine-claude -p goat2-engine-codex -p goat2-engine-acp --lib` exited 0 on Windows x64. API 78, Claude 72, Codex 70 and ACP 456 passed, with zero failures or ignored tests.
- `cargo fmt -p goat2-engine-api -p goat2-engine-claude -p goat2-engine-codex -p goat2-engine-acp -- --check` and `git diff --check` exited 0.
- `pnpm check:ratchets` exited 0 using Node 24.19.0 and Python 3.10 for the check. Changed-line discipline reported zero findings.
- These Windows checks cover Rust diff hash `4ff004e24f9e965e17198593a9a3f18f97ef95df`.
- The local pre-PR review found no issues in the lint changes (Rust diff hash `9b6f3c3b9b5c8c85840ea0235247f48652771f5e`, before the fixture corrections). GOAT v1's `packages/provider-core/src/server/spawnFailure.ts:92-125` at `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84` treats missing and non-directory candidates as absent. The cleanup preserves GOAT 2's existing handling on each platform.

NOT RUN: Native Unix Clippy and tests.
