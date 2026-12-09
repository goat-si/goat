# PART_HOT W3-2: split goat2-host-gateway oversized files

## Goal
Bring every non-test production file in `crates/goat2-host-gateway/src` to 1,000 lines or fewer,
with no behavior, public path or test-name change.

## Baseline & Audit Evidence
Baseline `origin/goat2` 489abb03f3. Files over 1,000 lines: `mcp_servers/mod.rs` 2,586 (about 950
production lines plus a 1,630-line inline test module), `gateway/webhooks.rs` 1,509 and
`gateway/store.rs` 1,012. `gateway/tests.rs` (2,602) is a test file and the ratchet skips it. The
crate makes no `tracing` or `log` calls, so no log targets move.

## Decisions
- `mcp_servers/mod.rs`: the inline test module moved verbatim (dedented) to `mcp_servers/tests.rs`
  behind `#[cfg(test)] mod tests;`, so tests keep their `mcp_servers::tests::<name>` paths.
  Production code stays in `mod.rs` (955 lines).
- `gateway/webhooks.rs` (773) keeps the types, the gateway struct, endpoint registration,
  `validate_endpoint` and `prune_sliding_window` (used by the unauthenticated rate-limit state).
  Private child `webhooks/verify.rs` (616) holds the delivery verification pipeline in a second
  `impl WebhookIngressGateway` block plus its parsing and HMAC helpers. Private child
  `webhooks/signing.rs` (138) holds the signature and credential-scrubbing functions, re-exported with
  `pub use` at their old `gateway::webhooks::*` paths.
- `gateway/store.rs` (717) keeps `GatewayStore` and the scope, status and scheme codecs. Private
  child `store/sqlite.rs` (306) holds the SQLite open, hardening, schema and migration helpers;
  `tighten_sqlite_files_best_effort` keeps its gateway-wide visibility through a `pub(super) use`.
- `scripts/ratchets.json` untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_w3-2-host-gateway-split | W3-2 lane | this split | see PR (2026-12-10), open |

## Verification Proofs
Observed on Linux: `cargo test -p goat2-host-gateway` all pass, and `cargo test -p goat2-host-gateway
-- --list` gives the same 59 test names before and after. Also clean: `cargo clippy -p
goat2-host-gateway --tests -- -D warnings`, `cargo fmt --all --check`, `cargo check --workspace
--all-targets --locked`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` (0 problems),
`node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings). A whitespace-normalized line
comparison of old and new files shows only module, import and visibility lines, the new `impl`
header, three module doc lines and rustfmt rewraps. Independent review (Codex gpt-6.1-terra, xhigh):
no findings, PASS.
NOT RUN: Windows and macOS builds, full CI (`scripts/ci-full.sh`).

## Open Gaps
None known.
