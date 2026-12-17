# Claude path steers and disabled MCP entries

Base `c4cd423907fc5979bfb01af3fe264875222c1eaf`.

## Plan and audit

- Trace the shared start and steer delivery in `crates/goat2-engine-claude/src/engine/session.rs:96,337`. Exercise CLI command recognition with synthetic prompts and a loopback responder, then pin the result in wire tests including intentional commands and skill blocks.
- At `crates/goat2-contracts/src/skills_mcp.rs:124,277` stored entries ignore disabled and write inputs reject it. Accept the inverse flag on read, keep one canonical enabled bit on disk and on output, and let either opt-out win. Preserve fixed input diagnostics and test malformed fields.
- Verify reload and re-enable through the existing pre-resolution check at `crates/goat2-host-gateway/src/mcp_servers/mod.rs:547`. Project files bypass it. Keep disabled names blocked across explicit and blanket approvals in `crates/goat2-engine-claude/src/project_mcp.rs:305`.
- Check focused Rust suites, formatting, Clippy, ratchets, layers, discipline and diff hygiene, then review the final commit independently before publication.

## Findings and implementation

- A local stream-json probe against a loopback responder on Claude Code 2.1.348 preserved ordinary multi-component paths even during an active turn. A raw command and a single command block both dispatched. Appending an empty text block instead delivered the original text literally. The wire regression failed on the original command-eligible string. The change is defensive for paths. It uses the existing command classifier, so ambiguous single-component names and intentional skill commands keep their behavior.
- The MCP regressions failed before their respective fixes. The write and redacted settings paths refused the field, project approval let a disabled server through, user and imported configs lacked denials, and a pending sign-in could complete after disabling. The host now normalizes the flag before resolving sessions. Inactive OAuth records remain available for re-enable and revocation.
- Project entries use the project-specific exclusion list. Claude's user and imported configs require name-based denial rules. Existing rules remain intact. An isolated marker probe confirmed the user and import rules kept disabled entries off while enabled siblings ran.
- The real-CLI test in `crates/goat2-engine-claude/tests/project_mcp_trust.rs` now checks explicit disable and re-enable under blanket approval. Its first combined run placed fixtures inside another Git repository, changing two existing trust cases. With the normal test temp root outside a repository, the same compiled test binary passed all 18 cases with `GOAT2_REAL_CLAUDE=1` and `--include-ignored`.

## Local checks

- `RUST_TEST_THREADS=4 cargo test --locked --no-fail-fast -p goat2-contracts -p goat2-engine-claude -p goat2-host-gateway -p goat2-host-ports -p goat2-host-mcp --lib --test generated --test w4_3_skills_mcp --test project_mcp_trust --test wire_replay --test skill_dispatch --test launch` passed 1,218, failed 0. The one opt-in case ran separately above. All seven new regressions passed, including contract generation checks in the same run.
- `cargo fmt --check`, `git diff --cached --check`, and `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` passed. Both metadata and manifest checks found 67 crates and zero violations.
- NOT RUN: release or full workspace test suites. This change targets the five crates above.
- `pnpm check:ratchets` passed with 14,317 of 14,339 host facade lines. No ceilings changed.
