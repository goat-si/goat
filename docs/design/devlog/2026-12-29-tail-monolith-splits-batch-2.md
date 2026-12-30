# 2026-12-29 — Tail Monolith Splits Batch 2 (C4)

- **Branch:** `feat/tail-monolith-splits-batch-2`
- **Base (`origin/goat2`):** `52ab93e2ca1a681db721e3935e989062940937d4`
- **Implementation SHA:** `85354b428f62063a166be847019812ccd1d8e88c`
- **Work Class:** C4 (security-sensitive browser upload containment, direct-CDP input guards, Chrome engine routing, local embedding model lifecycle, and fleet updater fencing/allowlist pins)

## Scope & Decomposition Summary

Decomposed the final 5 untouched tail `>1,000L` production Rust files (5,081 lines total) into cohesive `<=1,000L` submodules (max 507 lines), clearing **5** files from `rust-file-lines-over-1000` (`118` ceiling -> `108` current) with **0** edits to external crates and **0** lines touched in `crates/goat2-host-core/src`.

| Root File (Before -> After) | New Submodules | Deduplicated Helpers (Replacement Check) |
|---|---|---|
| `crates/goat2-host-screen/src/direct_cdp/ops_input.rs` (1,038L -> 130L) | `ops_input/target.rs` (251L), `ops_input/dispatch.rs` (287L), `ops_input/actions.rs` (464L) | `active_text_translation`, `click_clear_and_insert`, `parse_timeout_ms`, `deadline_with_timeout`, `call_admitted_element_op` |
| `crates/goat2-host-screen/src/screen/engines/port.rs` (1,016L -> 313L) | `port/state.rs` (94L), `port/helpers.rs` (114L), `port/open.rs` (339L), `port/tab_port.rs` (205L) | `previous_engine`, `requested_plan` |
| `crates/goat2-host-screen/src/screen/upload_guard.rs` (1,009L -> 38L) | `upload_guard/policy.rs` (328L), `upload_guard/roots.rs` (289L), `upload_guard/staging.rs` (384L) | `component_matches` (unified across `strip_prefix_fs`, `path_eq_fs`, `path_inside_fs`), `legacy_home_env` (`cfg(windows)`) |
| `crates/goat2-host-memory/src/memory/model_manager.rs` (1,011L -> 507L) | `model_manager/types.rs` (102L), `model_manager/lifecycle.rs` (416L) | `build_embedder_config`, `is_failed_state`, `last_used_elapsed` |
| `crates/goat2-host-service/src/service/fleet_updater/live_backend_ops.rs` (1,007L -> 173L) | `live_backend_ops/probe.rs` (284L), `live_backend_ops/apply.rs` (504L), `live_backend_ops/sync.rs` (165L) | `server_update_selectability`, `find_ocx_install`, `ocx_shell_command_and_path`, `run_runtime_installer`, `read_post_update_version` |

## C4 Security & Allowlist Invariants Preserved

1. **`crates/goat2-host/tests/vault_fence_starts.rs` allowlists:**
   - `goat2-host-memory/src/memory/model_manager/metered.rs` (2 starts, `Asks`): untouched.
   - `goat2-host-service/src/service/fleet_updater/live_backend_ops.rs` (1 start, `Asks`): `ssh_route_configured` retains the exact single `Command::new(ssh)` and `goat2_host_kit::fenced_start::output_behind_fence(&mut cmd)` in `live_backend_ops.rs`; zero `Command::new(` calls in `live_backend_ops/{probe,apply,sync}.rs`.
2. **`upload_guard`:** `O_NOFOLLOW` descriptor-bound traversal on Unix, `GetFinalPathNameByHandleW` handle-bound containment on Windows, secret/credential/dotenv/OS sensitive path refusal, broad/personal root rejection, and `upload_guard_dir.rs` integration preserved verbatim.
3. **`ops_input`:** `in_open_frames` withheld-subframe refusal, `Effect.started` `refused` vs `lost_channel` contract, `dispatch` dialog race, `pending_file_chooser.accepting`, and closed-shadow node admission checks preserved verbatim.
4. **`engines/port`:** Strict per-call engine pinning (explicit Chrome never falls back to `Builtin`), per-action `ChromeAction` authorization, and `MAX_TRACKED` eviction restricted to `Builtin` tabs preserved verbatim.
5. **`model_manager`:** Manifest/checksum/download modules untouched; embedder lock ordering, `set_enabled` toggle serialization, memory-pressure suppression/unload, and idle reaper recheck preserved verbatim.
6. **`live_backend_ops`:** `FencedUpdate` staging, `checked_installs` identity recheck, OpenCodex `--plan` / `--expect-link`, and remote update prepare budget invariants preserved verbatim.

## Cross-Model C4 Review

- **Reviewer:** Codex `anthropic/claude-opus-5-6` (`reasoningEffort: high`, `runtimeMode: full-access`), Round 1 on `85354b428f`.
- **Verdict:** `APPROVE` — **0 P0, 0 P1, 0 P2**.
- **P3 nit addressed:** Qualified rustdoc intra-doc links in `crates/goat2-host-screen/src/screen/engines/port.rs` (`[super::routing::plan]`) and `crates/goat2-host-memory/src/memory/model_manager/lifecycle.rs` (`[goat2_memory::semantic::BekkoInferenceBackend::can_retry_load]`).

## Verification

- `scripts/disk-preflight.sh` -> OK (`dev-machine-check` OK, kache 2.4.0)
- `cargo fmt --all -- --check` -> PASS (0 diffs)
- `cargo clippy --locked --all-targets -p goat2-host-screen -p goat2-host-memory -p goat2-host-service -- -D warnings` -> PASS (0 errors, 0 warnings)
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-service` -> PASS (879 passed, 0 failed)
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test vault_fence_starts` -> PASS (`every_program_start_has_a_reason` ok, 1 passed, 0 failed)
- `TMPDIR=$(realpath "$TMPDIR") RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-screen --lib screen::upload_guard::tests` -> PASS (12 passed, 0 failed)
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-screen --lib direct_cdp::ops_input` -> PASS (31 passed, 0 failed)
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-screen --lib screen::engines::port` -> PASS (20 passed, 0 failed)
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-memory --lib memory::model_manager` -> PASS (24 passed, 0 failed)
- Full-crate runs noted pre-existing macOS host-environment test failures outside write scope:
  - `goat2-host-memory`: 469/470 passed; `memory::mcp::tests::derive_project_key_disambiguates_colliding_cwd_basenames` fails on macOS APFS `EILSEQ` for non-UTF-8 filename `target-\x80` (untouched file).
  - `goat2-host-screen`: 1,398/1,401 passed under uncanonicalized macOS `TMPDIR` (`/var/folders` -> `/private/var/folders` mismatch in 2 untouched `shot_browser_tests` and 1 `upload_guard_tests` test documented in `2026-12-23-screen-ingest-diet.md`; passes 12/12 with canonical `TMPDIR`).
- `pnpm check:ratchets` -> PASS (`rust-file-lines-over-1000`: `108 / 118`, 5 files cleared)
- `python3 scripts/check-layers.py --manifests` -> PASS (`80 crates, 0 without a layer, 0 layer violations`)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)`)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`
- `git diff --stat origin/goat2..HEAD -- crates/goat2-host-core/src` -> empty (0 lines)
- `NOT RUN:` Linux and Windows cross-compilation (`xwin` / Linux target builds will run on PR CI).
