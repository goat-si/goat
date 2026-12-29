# Thread Store Blob Private-Key Redaction

## Goal
Prevent C4 PEM private-key body leaks in `goat2-thread-store` unified diff scrubbing (`scrub_unified_patch_with` and stored `FileChange` patch blobs / `diff_str`), aligning `crates/goat2-thread-store/src/blob.rs` with PR #7791 and `goat2_secret_redaction` while keeping `blob.rs` within 1,000 lines and preserving Layer 0 boundaries.

## Baseline & Audit Evidence
- Baseline `origin/goat2`: `4bc33b8cce27ead7bef0936cb943c97cc210584e` (2026-12-29).
- Reference PR #7791 branch `origin/feat/engine-dedup-process-redaction-attachments`: `c5621a5c5048ae859f60614b81f9964256b38462` (`crates/goat2-engine-api/src/tool_redaction.rs`).
- **Observed root causes in `crates/goat2-thread-store/src/blob.rs` (`4bc33b8cce`):**
  1. `scrub_unified_patch_with` redacted each `+`/`-`/` ` hunk body line individually before `scrub_hunk_sides` reconstructed the `-` and `+` sides. Because `pem-private-key-header` in `packages/secret-redaction/rules.json` matches `-----BEGIN ... PRIVATE KEY-----` on a single line, the header line was replaced with `[REDACTED]` first, preventing `pem-private-key-block` and `pem-private-key-header` from matching the multi-line base64 body and `-----END ... PRIVATE KEY-----` footer in `scrub_hunk_sides`.
  2. `scrub_hunk_sides` mutated `lines` in place during the `b'-'` pass before building the `b'+'` view and skipped `side.len() < 2`. When a PEM header/footer sat on context (` `) lines around replaced `-` and `+` bodies, the `b'-'` pass replaced the context header with `[REDACTED]`, leaving the `b'+'` body unredacted.
  3. Minor redaction drift vs `goat2_secret_redaction` / `tool_redaction.rs`: `blob.rs` duplicated `redact_json_credentials` (`redact_value`) and `insert_apart`, and `redact_item_metadata` duplicated `ScreenRunMeta` scrubbing without checking `cell_id`, `error_code`, and `steps`.
- **Observed red-first proof (prior to fix):** Running `RUST_TEST_THREADS=4 cargo test --locked -p goat2-thread-store pem_` failed in `blob::seal_tests::seal_file_change_patch_redacts_pem_private_key_blocks_across_diff_lines` and `blob::seal_tests::prepare_item_and_seal_tool_outputs_redact_pem_keys_in_patch_and_diff_str`, leaking raw base64 PEM bodies and `-----END ... PRIVATE KEY-----` footers.

## Decisions
1. **Align `scrub_unified_patch_with` with `tool_redaction.rs` (PR #7791) inside `crates/goat2-thread-store/src/blob.rs`:** Collect raw hunk body indices first, evaluate both `-` (` ` + `-`) and `+` (` ` + `+`) hunk views against unmodified `lines` into a `BTreeMap<usize, String>`, collapse line-reducing multi-line secrets fail-closed across `changed_span` using `goat2_secret_redaction::replacement()`, and apply line redaction once at the end. Do not add new Layer 0 crate dependencies or touch `Cargo.toml`.
2. **Eliminate redaction drift inside `blob.rs`:** Delegate `redact_value` to `goat2_secret_redaction::redact_json_credentials`, reuse `goat2_secret_redaction::insert_apart` in `redacted_copy`, and extract `scrub_screen_run_fields` (sharing the two `ScreenRunMeta` paths and adding fail-closed checks for `cell_id`, `error_code`, and `steps`). `blob.rs` is 840 lines (`<= 1,000`).
3. **Independent C4 review (read-only):** Completed via `antigravity` `gemini-4-hydrogen` (`thought_level: "high"`), returning `NO P0/P1 FINDINGS` and three P3 notes; added CRLF + `\ No newline at end of file` + blank-line encrypted PEM test cases in `crates/goat2-thread-store/src/blob/seal_tests.rs`.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `fix/thread-store-blob-private-key-redaction` | patch-redaction lane | `crates/goat2-thread-store/src/blob.rs`, `crates/goat2-thread-store/src/blob/seal_tests.rs`, devlog | `4bc33b8cce` base + fix commit (2026-12-29) |

## Verification Proofs
- `scripts/disk-preflight.sh` -> observed pass (`708 GB free`, `kache 2.4.0` ok).
- `cargo fmt --all -- --check` -> observed pass (exit 0).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-thread-store` -> observed pass (all unit and integration test targets, 0 failed).
- `cargo clippy --locked --all-targets -p goat2-thread-store -- -D warnings` -> observed pass (exit 0).
- `pnpm check:ratchets` -> observed pass (all ratchets pass).
- `python3 scripts/check-layers.py --manifests` -> observed pass (`80 crates, 0 without a layer, 0 layer violations`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> observed pass (`0 finding(s)`).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> observed `0`.
- `git diff origin/goat2 -- crates/goat2-host-core/src | wc -l` -> observed `0`.
- `NOT RUN:` Full workspace `cargo test --workspace`, `apps/web`, `apps/desktop`, and native mobile suites (scoped to `goat2-thread-store` per Stage 1 Fast CI batching).

## Open Gaps
- None. Branch awaits Stage 1 Fast CI and `[GOAT2GOAT]` `ci:train` batch merge.
