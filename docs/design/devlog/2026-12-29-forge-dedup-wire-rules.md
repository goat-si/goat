# Forge Wire Rules Deduplication and Secret-Echo Key Fix

## Goal
Eliminate duplicated wire-rule implementations across native forge providers under `crates/goat2-host-forge/src/forge/` by introducing a neutral `native/providers/shared/` module and reusing `pr_read_decode.rs`, while closing the P3 credential-echo gap where `contains_value` in `crates/goat2-host-forge/src/forge/mod.rs` skipped JSON object keys.

## Baseline & Audit Evidence
- Baseline: `51d05d1650` on `origin/goat2` (2026-12-29).
- Observed in code & read-only research lanes (`thr_8ac8920c8516ed6c9064b89e10b93a93`, `thr_8aca920c851770439060b89e10b551bc`):
  1. **Read validation (2x)**: `crates/goat2-host-forge/src/forge/native/providers/github/wire.rs:234-397` duplicated `crates/goat2-host-forge/src/forge/pr_read_decode.rs:8-169`, and `v1_wire/backend.rs:321-355` re-implemented a 4-variant subset (`CheckoutInfo | Timeline | Diff | Contents`).
  2. **List scope (3x)**: `github/wire.rs`, `v1_bridge/list_scope.rs`, and `v1_wire/backend.rs` duplicated identical SHA-256 `scope_id` and `scope_hash` construction; `github/wire.rs` alone forwards `refresh: true` and accepts `server_filtered_fields`.
  3. **Patch-path parser (4x) & path quoting (5x)**: `v1_wire/patch_paths.rs`, `github/diff_paths.rs`, `gitlab/contents_paths.rs`, and `v1_bridge/diff_paths.rs` duplicated `parseDiffFilePaths` (with GitLab filling missing old/new sides from the present side); `v1_wire/patch_paths.rs`, `github/diff_page.rs`, `gitlab/diff.rs`, `cursor_origin/diff.rs`, and `gitcafe/mapping/diff.rs` duplicated `quoteGitPatchPath`.
  4. **URI encoding (7x)**: `github/api.rs`, `github/actions_ci_dispatch.rs`, `gitlab/api.rs`, `azure_devops/repo_ref.rs`, `bitbucket/reads.rs`, `forgejo/branch.rs`, and `cursor_origin/paths.rs` duplicated `encodeURIComponent`; `github/api.rs`, `gitlab/mapping.rs`, and `azure_devops/repo_ref.rs` carried three distinct `percent_decode` error modes (`lossy`, `strict`, `all_or_nothing`).
  5. **Write-method lists (4x)**: `v1_wire/rules.rs`, `v1_bridge/write_rules.rs`, and `gitlab/write_input.rs` shared the 28-method base table (`BASE_WRITE_METHODS`), while `github/wire.rs` uniquely adds `pr.stack_action` (29 methods, mutating).
  6. **P3 credential-echo check**: `crates/goat2-host-forge/src/forge/mod.rs:871-881` (`contains_value`) walked `serde_json::Value::Object` via `items.values()` only, skipping JSON object keys and lacking an empty-secret guard.

## Decisions
1. **Submodule layout under `crates/goat2-host-forge/src/forge/native/providers/shared/`**: split by domain (`uri.rs`, `patch_paths.rs`, `list_scope.rs`, `pr_read.rs`, `write_methods.rs`) rather than a flat two-file layout so each rule family has crisp typed boundaries and every `.rs` file stays well under 1,000 lines.
2. **Exact invariant preservation**:
   - `list_scope::list_scope` preserves the exact SHA-256 JSON array layout so saved pagination cursors remain byte-compatible.
   - `list_scope::decode_list` takes `allow_server_filtered_fields: bool` (`true` for GitHub only, `false` for `v1_wire`), and `list_scope::list_params` takes `include_refresh: bool` (`true` for GitHub only).
   - `patch_paths` provides both `parse_diff_file_paths` (absent sides stay `None`) and `parse_diff_file_paths_filled` (GitLab/v1_bridge/Azure `contents` fill missing sides).
   - `write_methods` exposes both `BASE_WRITE_METHODS` (28) and `GITHUB_WRITE_METHODS` (29, including `pr.stack_action`), plus `is_mutation_method(method, allow_stack_action)`.
   - `uri` exposes `encode_component` and the three explicit decode modes (`percent_decode_strict`, `percent_decode_lossy`, `percent_decode_all_or_nothing`).
   - `v1_bridge/diff_paths.rs` was removed after `v1_bridge/contents.rs` moved to `shared::patch_paths::parse_diff_file_paths_filled`.
   - `v1_bridge/credential_guard.rs` keeps its array-index check (`index.to_string().contains(token)`) for v1 JS `Object.entries(array)` parity.
3. **P3 fix**: introduced `crate::forge::json_contains_secret` in `crates/goat2-host-forge/src/forge/mod.rs` (empty-secret guard + JSON object key and value traversal), reused by `contains_value`, `pr_writes.rs`, `v1_wire/rules.rs`, and `gitlab/mapping.rs`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/forge-dedup-wire-rules` | D5 Forge Wire Rules dedup | `crates/goat2-host-forge/src/forge/**` + devlog | `3833af912198228be23bcb41903e0d2327371fc4` (code), devlog commit appended on branch (2026-12-29) |

## Verification Proofs
- **Red -> Green P3 proof** (observed on `crates/goat2-host-forge/src/forge/mod.rs` `forge::secret_echo_tests::contains_value_rejects_secret_in_json_object_key`):
  - Before fix (`mod.rs:876` scanning `items.values()` only): `cargo test --locked -p goat2-host-forge contains_value_rejects_secret_in_json_object_key` -> FAILED (exit 101, panic at `mod.rs:959:9`).
  - After fix (`json_contains_secret` scanning keys + values): `cargo test --locked -p goat2-host-forge contains_value_rejects_secret_in_json_object_key` -> PASSED (`1 passed; 0 failed`).
- **Forge crate test & static checks** (observed on commit `3833af912198228be23bcb41903e0d2327371fc4`):
  - `scripts/disk-preflight.sh` -> ok (721 GB free, kache 2.4.0 ok).
  - `cargo clippy --locked --all-targets -p goat2-host-forge -- -D warnings` -> exit 0, 0 warnings.
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-forge` -> exit 0 (`1010 passed; 0 failed; 2 ignored`; note: under unconstrained default parallel threads, pre-existing `forge::git_actions::status_cache_tests::warm_status_reads_reuse_the_repository_paths` hit a TTL cache miss once, passing in 0.27s standalone and in the `RUST_TEST_THREADS=4` full run).
  - `cargo fmt --all -- --check` -> exit 0.
  - `pnpm check:ratchets` -> all ratchets pass (`rust-file-lines-over-1000` 116/118, 0 over 5000, 0 `todo!`/`unimplemented!`).
  - `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 80 crates, 0 without a layer, 0 layer violations`.
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`.
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
  - `git diff --stat -- crates/goat2-host-core/src` -> `0` lines.
  - File line counts: all modified/new `.rs` files <= 982 lines (`mod.rs` 982, `pr_writes.rs` 941, all others <= 672).
  - Independent C4 security review (`thr_2d3627fd1c00906f074554f00d1a8f46`, `antigravity` `gemini-4-hydrogen` high): `APPROVE`, `0 P0/P1 findings`.
- `NOT RUN:` full workspace `cargo test --workspace` (scoped to `-p goat2-host-forge`, deferred to Stage 1 Fast CI / `ci:train`); TypeScript/web/mobile builds (no non-Rust code changed).

## Open Gaps
- None blocking. Ready for Stage 1 Fast CI and coordinator `ci:train` batch merge.
