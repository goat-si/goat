# E5: REPL and Hub Replication Splits, CORS/Auth and Timestamp Deduplication

## Goal

Reduce `rust-file-lines-over-1000` by splitting the two remaining monoliths in this scope, `control/repl.rs` and `auto_hub/transfer/replication.rs`, and replace local REPL CORS/auth and timestamp code with the shared helpers. Route behaviour stays the same.

## Baseline & Audit Evidence

- **Original baseline (2026-12-29):** `4bc33b8cce27ead7bef0936cb943c97cc210584e`. The first version of this branch (`1ee2b379738b06f771370bdfcb4853503cdf6abb`) split seven files over 1,000 lines.
- **Current baseline (2026-12-30):** `e4cdcaf8e03b88c5f376161ffe006827fe5ef336` (#7971). It had already split or reduced five of the seven: `board_collab.rs`, `guards.rs`, `proactive/harvester.rs`, `runner/dispatch.rs` and `team_routines.rs`.
- **Merged base tip (2026-12-30):** `43961994af5dbfb749d2d20af9c67c7926808e60`. It adds #7950 and #7976, which change no Rust source. #7950 makes the test and comment totals report-only.
- **Observed on the current baseline:** `auto_hub/transfer/replication.rs` has 1,027 lines and `control/repl.rs` has 1,167. Neither changed between the two baselines, nor did `cache_keepwarm.rs`.

## Decisions

1. **#7971 wins where both branches split the same file.** The five areas above and `watchdog/reports.rs` match `origin/goat2` exactly. This branch's parallel submodules (`board_collab/wake.rs`, `guards/{finish,observer,timer}.rs`, `runner/dispatch/ticker.rs`, `team_routines/{executor,loader}.rs`) are removed.
2. **`replication.rs` (613 lines) + `replication/reserve.rs` (274) + `replication/receipts.rs` (190).** Standby probing and reservations, and receipt checks and Clean certification, are separate from block streaming. The code is moved without logic changes.
3. **`control/repl.rs` (869 lines, tests inline) + `repl/response.rs` (305).** Preflight and origin headers use `control::fleet_http::{cors_preflight_response, attach_origin_cors}`. The bearer check uses `goat2_host_kit::util::token_eq`, which already rejects empty credentials, so the separate empty check is gone.
4. **`cache_keepwarm.rs`** formats times with `goat2_host_kit::util::rfc3339_from_ms`.
5. **Test and comment totals do not grow.** The REPL tests stay inline, so no test file is added. A small request helper replaces 16 copies of the authenticated POST, which makes room for `repl_route_cors_preflight_enforces_exact_origin_allowlist`. No assertion was removed.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/bot-scheduler-control-dedup-and-splits` | E5 | `goat2-host-bot`, `goat2-host-control-runtime` | Forward merge of `43961994af5dbfb749d2d20af9c67c7926808e60` into `1ee2b379738b06f771370bdfcb4853503cdf6abb` (2026-12-30), #7839 |

## Verification Proofs

Observed on the forward merge tree (2026-12-30):

- `cargo fmt --all -- --check` -> PASS.
- `cargo clippy --locked -p goat2-host-bot -p goat2-host-control-runtime --all-targets -- -D warnings` -> PASS.
- `cargo check --locked -p goat2-host` -> PASS.
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-control-runtime --lib -- control::repl` -> 8 passed, 0 failed.
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-bot --lib -- auto_hub::transfer::replication cache_keepwarm` -> 30 passed, 0 failed.
- `pnpm check:ratchets` -> PASS. Against the merged base tip, `rust-file-lines-over-1000` goes from 21 to 19 and `test-lines-total` goes from 2720187 to 2720185. `test-files-total` (7797) and `comment-lines-total` (372625) are unchanged.
- `python3 scripts/check-layers.py --manifests` and `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS.
- `.dSYM` bundles in `target/debug/deps`: 0.

NOT RUN: full `goat2-host-bot` and `goat2-host-control-runtime` suites, `goat2-host-scheduler` tests (its sources equal the baseline), Windows and Linux builds.

## Open Gaps

- **P3:** at `e4cdcaf8e03`, `proactive/unanswered.rs` and `work_ledger/safety.rs` in `goat2-host-bot` still parse RFC 3339 inline. A follow-up can move them to one shared parser.
