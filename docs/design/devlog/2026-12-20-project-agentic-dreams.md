# Agentic Dreaming for project memory

## Goal and baseline

On `goat2` at `1eaad81225e41cb1be7b19c30289747c9737a2d5`, a single project entry disabled the entire agentic pass in `crates/goat2-host-memory/src/memory/dream/transaction.rs:279`. Regression tests at `abd6dab2c` reproduced both the project scope fallback and a completed local run after provider retries failed.

## Decisions and review

The owner reserved local consolidation for explicit Local mode and pressure runs. At code tip `d1aa19df923862ceafb24af9bb5e168ebcd32ca7` on `fix/memory-dream-project-scope-agentic`, the host bounds the original ordered prefix before separating shared evidence from each project. Each session receives a fresh sandbox. Project tools see only the canonical main page and numbered parts. Stage 3 and 4 check the originating session again in `crates/goat2-host-memory/src/memory/dream/transaction/agentic.rs:128`. An unavailable provider or exhausted retry returns the existing failed status with the cursor untouched. Filtered noise produces no page edits. The wildcard policy already preserves explicit grants in `crates/goat2-host-memory/src/memory/dream/model_tier.rs:232`.

Independent review identified partial commits, failed-run housekeeping and history or sync operations left by compensating writes. Tests reproduced each issue. The final implementation checks mixed approvals and all page edits before the first write under the store lock in `crates/goat2-host-memory/src/memory/service/store_ops.rs:588` and `crates/goat2-memory/src/store_files.rs:276`. Rejection discards staged edits. After the commit point, a storage failure leaves the manifest for existing roll-forward recovery. The public Dream now command reports provider failure without appending a completed run or expiring approvals.

## Verification

Observed on the code tip above on Linux.

- `cargo fmt --check` exited 0.
- `cargo clippy --locked -p goat2-host-memory -p goat2-host-core --all-targets -- -D warnings` exited 0.
- `cargo test --locked -p goat2-host-memory` passed 357 tests with zero failures or ignored tests.
- `cargo test --locked -p goat2-memory` passed 174 tests with zero failures or ignored tests.
- `python3 scripts/check-layers.py --manifests` found zero violations.
- `git diff --check 1eaad81225e4 HEAD` exited 0.

NOT RUN: live provider calls, packaged client interaction, cross-OS and crash injection during mixed writes. The tests use isolated stores and controlled runners. Web failure handling and mobile status bindings were inspected in source. No wire contract changed.
