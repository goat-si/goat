# Base red on goat2, 2026-12-07

## Goal
`origin/goat2` builds and its known red checks pass again: the MCP registry contract test, the
goat2-host-memory clippy gate, goat2-host-core `terminal::tui_tests`, and the
`rust-file-lines-over-1000` ratchet back under its ceiling without raising it.

## Baseline & Audit Evidence
Baseline `b27d10f419` (goat2 tip when the work started), rebased onto `58f583d5e3`.

- Observed: `cargo test -p goat2-host-mcp --lib mcp::tests::registry_schema_fields_match_structs`
  fails on `b27d10f419` for `origin.report` (left `{clientRequestId, status, summary}`, right adds
  `attachments`). The catalog schema in
  `crates/goat2-host-mcp-catalog/src/catalog/remote_dispatch.json` already lists `attachments`;
  the test round-trips the first example, which has none, and `OriginReportArgs.attachments` is
  skipped on the wire when `None` (#4278).
- Observed: `cargo clippy -p goat2-host-memory --all-targets -- -D warnings` fails with
  `clippy::while_let_loop` in `first_url_host` (`crates/goat2-host-memory/src/memory/dream.rs`).
- Observed: `cargo test -p goat2-host-core --lib terminal::tui_tests` on `3ef21db4c1`: 1 passed,
  11 failed, all at the fixture's `Arc::get_mut(&mut host.inner).unwrap()`
  (`crates/goat2-host-core/src/terminal/tui_tests.rs:161`). Cause, from reading code: `fb6fe139a9`
  (#4280) installs `HostMemoryLabels` with a `Weak` of `host.inner` inside `Host::open`, and
  `Arc::get_mut` returns `None` while a `Weak` exists. `secret_requests` and the OpenCodex child
  syncer already defer their weak host references to `Host::start` for this reason.
- Observed: on `b27d10f419` goat2-host-core did not compile (E0061, #4290 + #4298 collision); the
  coordinator fixed it in #4320, which this branch is rebased on.
- Reported (coordinator): `rust-file-lines-over-1000` at 251/250;
  `crates/goat2-host-core/src/mcp/remote_attachments.rs` grew to 1292 lines in `7b874842ed`.

## Decisions
- Item 1 is a test fix: the registry test arm for `origin.report` adds `attachments` to the
  example, as the `thread.launch` and `task.create` arms already do. No schema change was needed.
- Item 3: the memory label resolver is installed at the top of `Host::start`. Labels are display
  only (Settings > Memory) and a served host is always started.
- Item 4: pure move. The sending half (`forward`, `forward_agent_files` and their helpers, with
  `SEND_ATTEMPTS`) moves to `crates/goat2-host-core/src/mcp/remote_attachments/send.rs` and is
  re-exported, so callers keep their paths. Owner side stays in `remote_attachments.rs` (883 lines); `send.rs` has 429.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_base_red_1207b` | fix-base-red lane | items 1-4 | see PR |

## Verification Proofs
On the branch rebased onto `58f583d5e3`:
- `cargo test -p goat2-host-mcp --lib mcp::tests::registry_schema_fields_match_structs`: 1 passed.
- `cargo test -p goat2-host-core --lib terminal::tui_tests`: 12 passed, 1 ignored (11 failed on `3ef21db4c1`).
- `cargo clippy -p goat2-host-memory -p goat2-host-core -p goat2-host-mcp --all-targets -- -D warnings`: clean.
- `cargo fmt --all --check`: clean.
- `pnpm check:ratchets`: pass, `rust-file-lines-over-1000` 250/250; MCP catalog codegen in sync.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Before the rebase (on `b27d10f419` plus the #4320 line): `cargo test -p goat2-host --test
  remote_attachments_pen2` 9 passed.

NOT RUN: full workspace tests, Windows and Linux runs, a bisect run of `fb6fe139a9^` (cause shown by
reading code and by the fix turning the 11 failures green).

## Open Gaps
None for this topic.
