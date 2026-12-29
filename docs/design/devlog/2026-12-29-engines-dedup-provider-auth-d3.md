# Provider auth split, sign-in/config-sync dedup, and Muse base-URL fail-closed fix (D3)

## Goal
Eliminate duplicated provider sign-in completion and driver config-sync paths in `goat2-host-engines`, split the 1,954-line `crates/goat2-host-engines/src/providers/auth.rs` monolith into cohesive submodules well under 1,000 lines each, and close the P2 fail-closed base-URL override gap for `muse` and unknown drivers in `crates/goat2-host-engines/src/providers/launch.rs`.

## Baseline & Audit Evidence
- Baseline commit: `4bc33b8cce` (`origin/goat2`, rebased from `51d05d1650`).
- **Observed (`crates/goat2-host-engines/src/providers/auth.rs`, 1,954L pre-change):** Exceeded the 1,000-line `rust-file-lines-over-1000` ceiling and duplicated the flow-answer tail with `crates/goat2-host-engines/src/providers/lifecycle.rs` (`auth_respond` vs `auth_complete`).
- **Observed (`crates/goat2-host-engines/src/providers/{instances,mod}.rs`):** Repeated the 3-driver config sync (`ACP_REGISTRY`, `ANTIGRAVITY`, `GROK`) across `Providers::open`, `write_instance`, `patch_existing_instance`, and `import_if_absent`.
- **Observed (`crates/goat2-host-engines/src/providers/launch.rs` vs `crates/goat2-host-ports/src/mcp/provider_secret.rs`):** `provider_secret_destination_origin` accepted `"muse"` (`https://api.meta.ai`) and `"replay"` (`http://127.0.0.1`), while `effective_secret_destination_origins_with_env` omitted `"muse"` and returned `Ok(vec![])` for `_ => &[]` (fail-open on unknown drivers).
- **Phase P Research Lanes (C4, `RESEARCH-GATE-01`):**
  - Lane 1 (`45a0ae21-27ff-4da1-bb8b-0a78153c0c52`): Audited `provider_secret.rs`, `launch.rs`, `crates/goat2-engine-sdk/src/muse/`, `origin/dev:packages/provider-muse/`, and `scripts/check-layers.py` (`goat2-host-engines` is Layer 2, `goat2-host-ports` is Layer 4).
  - Lane 2 (`33a7c2da-ecbf-4bde-92df-463f5db41caf`): Audited all `providers::auth` callers, `auth_respond` vs `auth_complete` invariants, 4x config sync ordering, `fence_change_tests.rs:437` (`read_dir` non-recursive scan expecting `"auth.rs: commit_secrets_and_instances_wal"`), and `scripts/check-discipline.ts` (`test-fixed-sleep` on extracted test files).

## Decisions
1. **`finish_flow_answer` (`crates/goat2-host-engines/src/providers/auth.rs` + `lifecycle.rs`):** Extracted the shared barrier-acquire, bounded driver call, `flow_id` check, `settle_sign_in`, conditional barrier release (`acquired_here` on error/mismatch, `auth_terminal || (!stored && acquired_here)` otherwise), and `reprobe_after_sign_in` tail into `Providers::finish_flow_answer` using `FlowAnswer::{Respond, Complete}`. Preserved `auth_complete`'s `Waiting`-only check, `auth_completing` single-completion guard, and `16_384` UTF-16 URL cap, as well as `auth_respond`'s `auth_running` admission and pre/post-lock `refuse_answer_during_check`. Also reused `reprobe_after_sign_in` in `sign_out_held`.
2. **`sync_driver_config` (`crates/goat2-host-engines/src/providers/instances.rs` + `mod.rs`):** Unified the 4x `ACP_REGISTRY` / `ANTIGRAVITY` / `GROK` runtime sync blocks into `instances::sync_driver_config` while keeping all disk write-ahead / save orders untouched (`write_instance`: secrets before instances; `delete_instance`: instances before secrets; `auth/environment.rs`: 2-phase WAL).
3. **`auth.rs` submodule split:** Split into `crates/goat2-host-engines/src/providers/auth.rs` (682L), `auth/barrier.rs` (194L), `auth/environment.rs` (258L), `auth/install.rs` (265L), and `auth/barrier_tests.rs` (633L), preserving all `pub` APIs and `pub(in crate::providers)` helpers. Updated `fence_change_tests.rs` (`collect_provider_sources`) to walk subdirectories under `src/providers` and track `"auth/environment.rs: commit_secrets_and_instances_wal"`.
4. **Muse & fail-closed base-URL override check (`crates/goat2-host-engines/src/providers/launch.rs`):** Explicitly matched `"muse"` (`MUSE_BASE_URL`, `MUSE_API_BASE`, `META_BASE_URL`, `META_API_BASE`, plus `--base-url` / `--base-url=<url>` in `launchArgs`) and `"replay"` (`&[]`), changed `_` to fail closed (`Err(...)`), and added a red-first parity test against `crates/goat2-host-ports/src/mcp/provider_secret.rs`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/engines-dedup-provider-auth-and-signin` | `thr_859ba4f8c515bf4ea141880f592ea335` | `goat2-host-engines` `providers/` | `a490d03955` (code), tip updated with devlog (2026-12-29) |

## Verification Proofs
- **Red-first test proof (`launch.rs` before fix):** `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-engines destination_origin` -> FAILED on `effective_destination_origins_matches_port_table_handles_muse_and_fails_closed_on_unknown` (`left: []`, `right: ["https://muse-proxy.example.invalid"]`).
- **On `a490d03955399276c9cbbf7a93bcaf198d7084f9` (observed):**
  - `scripts/disk-preflight.sh` -> ok (`725 GB free`, `kache 2.4.0` healthy).
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-engines` -> 525 unit + 3 `claude_host_crash` + 3 `claude_host_crash_reaper` + 1 `native_default` + 1 `usage_ledger_sqlite_memory` passed (0 failed).
  - `cargo clippy --locked --all-targets -p goat2-host-engines -- -D warnings` -> passed (0 warnings).
  - `cargo fmt --all -- --check` -> passed.
  - `python3 scripts/check-layers.py --manifests` -> `ok, 80 crates, 0 without a layer, 0 layer violations`.
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`.
  - `pnpm check:ratchets` -> passed (`rust-file-lines-over-1000` lowered to `115 / 118`).
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
  - `crates/goat2-host-core/src` changed lines -> `0`; max touched `.rs` file -> `979` lines (`providers/mod.rs`).
- **Independent C4 Review (`thr_e8b23a9c47bcaacfaec974d911243bb8`, `antigravity-4` / `gemini-4-hydrogen`):** Round 1 on `a490d03955` -> **`APPROVE`** (0 P0, 0 P1, 0 P2, 0 P3).
- `NOT RUN:` full `cargo test --workspace` (scoped to `goat2-host-engines` per Tier 2 / task requirements; Stage 1 Fast CI / `ci:train` runs full workspace checks).

## Open Gaps
- None. Ready for Stage 1 PR Fast CI and `ci:train` batch merge.
