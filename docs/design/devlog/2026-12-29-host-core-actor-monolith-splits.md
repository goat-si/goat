# Host-Core Actor Monolith Splits (`core/actor/*`)

## Goal
Decompose and deduplicate all 6 >1,000-line Rust monoliths under `crates/goat2-host-core/src/core/actor/` (`permit.rs`, `started.rs`, `resolve.rs`, `accept.rs`, `bot_write.rs`, `finish.rs`) so every production and test `.rs` file in those modules is <= 1,000 lines, while keeping `host-core-src-lines` strictly <= the `81,087` baseline on `origin/goat2`, preserving all `ENGINE_CWD_ALLOWLIST` pins in `actor/permit.rs`, and preserving 100% of actor state-machine semantics, `ActiveRun` / `AsideTurnLease` drop order, lock ordering, `pub(crate)` signatures, and tests.

## Baseline & Audit Evidence
- Branch started at `52ab93e2ca1` and rebased onto `origin/goat2` tip `2123945b07` (0 changes under `crates/goat2-host-core/src` between those two commits).
- Baseline `host-core-src-lines`: `81,087` (ratchet ceiling `81,182` in `scripts/ratchets.json`).
- Baseline >1,000-line monoliths under `crates/goat2-host-core/src/core/actor/`:
  - `permit.rs`: 1,240 total / 1,222 prod lines (allowlisted in `scripts/lib/ratchets.ts` `ENGINE_CWD_ALLOWLIST` for up to 6 `.engine.cwd` matches)
  - `started.rs`: 1,191 total / 1,191 prod lines
  - `resolve.rs`: 1,067 total / 1,067 prod lines
  - `accept.rs`: 1,065 total / 1,065 prod lines
  - `bot_write.rs`: 1,022 total / 248 prod lines (`#[cfg(test)] mod tests` at line 249)
  - `finish.rs`: 1,017 total / 1,017 prod lines

## Decisions
1. **Submodule layout (`#[path = "..."]` inside each actor slice):**
   - `crates/goat2-host-core/src/core/actor/permit.rs` (620L) + `crates/goat2-host-core/src/core/actor/permit/session_start.rs` (608L) — all 4 `engine.cwd` / `.engine.cwd` reads remain directly in `actor/permit.rs` (0 in `actor/permit/*.rs`).
   - `crates/goat2-host-core/src/core/actor/started.rs` (311L) + `crates/goat2-host-core/src/core/actor/started/goal_control.rs` (351L) + `crates/goat2-host-core/src/core/actor/started/turn_model.rs` (556L).
   - `crates/goat2-host-core/src/core/actor/resolve.rs` (662L) + `crates/goat2-host-core/src/core/actor/resolve/organize.rs` (427L).
   - `crates/goat2-host-core/src/core/actor/accept.rs` (681L) + `crates/goat2-host-core/src/core/actor/accept/policy.rs` (353L).
   - `crates/goat2-host-core/src/core/actor/bot_write.rs` (249L) + `crates/goat2-host-core/src/core/actor/bot_write/tests.rs` (777L).
   - `crates/goat2-host-core/src/core/actor/finish.rs` (695L) + `crates/goat2-host-core/src/core/actor/finish/children.rs` (317L).
2. **Honest deduplication & boilerplate reduction (no deleted tests, no `cfg(test)` gaming):**
   - Extracted `Actor::card(&self)`, `Actor::fold(&self)`, and `resolve::err_refusal` to replace repeated store lookups and multi-line refusal construction across the 6 actor slices.
   - Extracted `started::goal_control::run_or_finish_goal` (shared by `permit.rs` and `started.rs`), `started::turn_model::discover_personal_skill_roots` (shared by `turn_model.rs` and `permit/session_start.rs`), `accept::policy::push_accepted_events` (shared by `accept.rs` and `accept/policy.rs`), `resolve::answer_engine_request` and `resolve::simple_resolution`, and `permit::session_start::refresh_session_policy` / `build_memory_send_gate` / `strip_memory_from_spec` / `pressure_overflow`.
   - Deduplicated `child_result_inner` `accept_with_ceiling` wake path (`finish/children.rs`), `settled_row` `Exhausted` arms and `runtime_of` reads (`finish.rs`), duplicate `personal_memory_access` / `thread_ceiling` reads (`permit/session_start.rs`), sequential `refuse_start` branches and duplicate `resolve_owning_bot` (`permit.rs`), steer-to-followup downgrade checks (`accept.rs`), and direct `RequestResolved` open-request verification without `Vec` allocation (`accept/policy.rs`).
   - Preserved `#[inline(never)]` `BoxFuture` boundaries on `Actor::handle` and recursive actor entrypoints (`on_permit`, `on_checked_permit`, `on_started`, `on_goal_control`, `finish_goal_control`, `turn_model`, `fail_before_send`, `fail_before_send_with`, `accept_with_retry`, `accept_with_ceiling`, `resolve`, `organize`, `organize_with_ceiling`, `edit_queue`, `finish_run`, `finish_run_inner`, `child_result`).
3. **Independent C4 Review & P3 fixes:**
   - Round 1 C4 review (`codex` `anthropic/claude-opus-5-6`, `high`, `full-access`, thread `thr_a4288f7a809cf3293be9036306bb0572`) on commit `89d04fab8bcf` returned **PASS** (0 P0/P1/P2, 7 P3).
   - Fixed all 7 P3 notes before final verification: restored `usage_epoch` on shutdown error (`permit/session_start.rs`), re-read `host.inner.settings.get()` before `mcp_lazy::apply` on retry (`permit/session_start.rs`), restored `retry_undeclined_signin_keys()` ordering before `close_signins` (`finish.rs`), restored exact `Phase::Starting` replacement order (`started.rs`), unified `pressure_overflow` (`permit/session_start.rs`), restored the waiter-ordering comment (`finish/children.rs`), and updated this devlog.
4. **Zero edits outside the 6 actor targets + this devlog:** `core/mod.rs`, `Cargo.toml`, `scripts/*`, and all sibling actor/host modules are untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/host-core-actor-monolith-splits` | Actor monolith split lane | `crates/goat2-host-core/src/core/actor/{permit,started,resolve,accept,bot_write,finish}*` + devlog | `89d04fab8bcf` (R1 review); amended to final HEAD (2026-12-29) |

## Verification Proofs
- `scripts/disk-preflight.sh`: ok (712 GB free, `dev-machine-check: ok`).
- Working-tree `host-core-src-lines` after all edits: `81,086` (`-1` vs `81,087` baseline).
- Final-HEAD verification (`cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -p goat2-host-core -- -D warnings`, `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-core`, `cargo check --locked -p goat2-host --tests`, `pnpm check:ratchets`, `python3 scripts/check-layers.py --manifests`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `0 .dSYM` in `target/debug/deps/`) executed on final HEAD after amending commit (exact SHA and outputs reported in PR & `origin.report`).

## Open Gaps
- None after final HEAD verification passes and PR is opened against `goat2` (Stage 1 Batch/Train policy: do not merge directly).
