# 2026-12-29 — Screen & Channels Production Rust Monolith Splits

- **Branch:** `feat/screen-channels-monolith-splits`
- **Base:** `origin/goat2` (`4bc33b8cce2`)
- **Work Class:** C4 (security/isolation/auth-surface/attachment-safety invariants)
- **Status:** Ready for Stage 1 PR (`ci:train` batch merge; do not direct-merge)

## Objective

Decompose 4 production Rust monoliths (5,381 lines total) into cohesive, <= 1,000-line submodules clearing 4 entries from `rust-file-lines-over-1000`, eliminate intra-module boilerplate duplication, and preserve 100% of external imports, allowlist pins, and security/isolation invariants with zero edits outside the exact write scope.

## Plan & Pre-Build Audit (Phase P / A)

1. Audited all 4 monoliths and all `scripts/` allowlists (`scripts/ratchets.json`, `scripts/lib/ratchet-source.ts`, `scripts/secret-access.tsv`, `scripts/perf-guards-allowlist.json`, `scripts/lib/unwired-seams.ts`): **0** allowlist pins reference any of the 4 target files.
2. Verified `0` edits required in external crates or forbidden sibling files (`screen/tabs.rs`, `screen/tabs/{types,request_tab,reply}.rs`, `goat2-host-channels/src/lib.rs`, `unified_manager*`, `outbox_fence.rs`, `bridge_client*`, `slack/*`, `telegram/*`, `discord/*`, `slack_native/*`, `crates/goat2-host-core/src`).
3. Identified intra-module copy-paste helpers to consolidate cleanly while preserving exact behavior and lock ordering:
   - `cookie_guard/aliases`: `function_param_open` (3 copies), `global_member_host_kind` (2 copies), `SensitiveAliases::prop_kind` (3 copies).
   - `direct_cdp/pierce`: `build_field_descriptor` (2 copies in Pass 1 hidden inputs and Pass 2 visible/hidden fields).
   - `screen/live_control`: `queue_pending_release` (5 copies across `cut_remote`, `release_thread_for_connection`, `release_all_for_connection`, `revoke_by_tab_ref`, `revoke_all`) and `revoked_control_state` (2 copies across `notify_revoked_leases` and `send_input`).
   - `channels/attachments`: `clamp_max_bytes` (2 copies across `download_channel_attachments_batch` and `download_channel_attachment_impl`).

## Decomposition Summary (Phase B)

| Original Monolith | Before | After Split (all <= 655L) |
|---|---:|---|
| `crates/goat2-host-screen/src/screen/tabs/cookie_guard/aliases.rs` | 1,459L | `aliases.rs` (117L), `aliases/tokens.rs` (390L), `aliases/state.rs` (211L), `aliases/chain.rs` (392L), `aliases/collect.rs` (421L) |
| `crates/goat2-host-screen/src/direct_cdp/pierce.rs` | 1,420L | `pierce.rs` (123L), `pierce/origin.rs` (89L), `pierce/snapshot.rs` (655L), `pierce/snapshot_emit.rs` (260L), `pierce/nodes.rs` (170L), `pierce/pseudo.rs` (236L) |
| `crates/goat2-host-screen/src/screen/live_control.rs` | 1,154L | `live_control.rs` (294L), `live_control/guard.rs` (65L), `live_control/remote.rs` (156L), `live_control/take.rs` (263L), `live_control/revoke.rs` (280L), `live_control/input.rs` (174L) |
| `crates/goat2-host-channels/src/attachments.rs` | 1,348L | `attachments.rs` (116L), `attachments/sniff.rs` (270L), `attachments/fs_safety.rs` (76L), `attachments/download.rs` (361L), `attachments/multipart.rs` (95L), `attachments/tests.rs` (478L) |

## Verification & Proof (Phase C)

- **Disk preflight:** 371.8 GB free (`>= 80 GB` normal budget); `0` `.dSYM` bundles under `target/`.
- **Scope guard:** `0` lines touched in `crates/goat2-host-core/src` and `0` forbidden files touched.
- **Formatting:** `cargo fmt -p goat2-host-screen -p goat2-host-channels -- --check` -> exit `0`.
  - `NOT RUN: cargo fmt --all -- --check` (hits Windows `os error 206` CreateProcess command-line length limit across 80 crates; scoped `cargo fmt -p goat2-host-screen -p goat2-host-channels -- --check` passed exit `0` and CI runs `--all` on Linux).
- **Clippy:** `cargo clippy --locked --all-targets -p goat2-host-screen -p goat2-host-channels -- -D warnings` -> exit `0` (0 warnings).
- **Ratchets:** `pnpm check:ratchets` (Node 24.19.0) -> exit `0`; `rust-file-lines-over-1000`: **113 / 118** (4 monoliths cleared).
- **Layers:** `py -3 scripts/check-layers.py --manifests` -> `check-layers: ok, 80 crates, 0 without a layer, 0 layer violations`.
- **Discipline:** `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`.
- **Replacement Check:** `git grep --untracked` verified 1 definition each for `function_param_open`, `global_member_host_kind`, `prop_kind`, `build_field_descriptor`, `queue_pending_release`, `revoked_control_state`, `clamp_max_bytes` and `0` duplicate local helpers remaining.
- **Targeted Tests (all 100% passing):**
  - `cookie_guard` + `evaluate_guard` + `sinks_tests` + `contract_tests` + `ops_upload_tests` + `leapfrog::nth_first_last_and_filter_chains_pass_the_evaluate_guard`: **33/33 passed** (0 failed).
  - `direct_cdp::pierce::tests::*`: **9/9 passed** (0 failed).
  - `screen::live_control::tests::*`: **24/24 passed** (0 failed).
  - `goat2-host-channels` `attachments` + `outbound_upload_guard` integration tests: **17/17 passed** (0 failed) on Windows.
  - `NOT RUN: Unix-only #[cfg(unix)] tests in crates/goat2-host-channels/src/attachments/tests.rs (only_a_regular_file_at_the_path_itself_opens, a_staging_folder_that_is_a_link_is_refused, and the 0o600 permission assertion in cross_origin_redirect_strips_authorization_and_stages_0600_png)` — executed on a Windows host; Unix coverage runs in cross-platform CI (`ci:train` Linux/macOS runners).
- **Full Crate Runs (Windows host notes):**
  - `cargo test --locked -p goat2-host-channels`: 564/565 passed; 1 failure in untouched forbidden file `crates/goat2-host-channels/src/unified_manager_tests.rs:2242` (`PendingChannelOAuthStore::open(bad_path)` where Windows returns `ERROR_PATH_NOT_FOUND` -> `NotFound` on a file-as-parent path instead of Unix `ENOTDIR`).
  - `cargo test --locked -p goat2-host-screen`: 1,281/1,288 passed (1 ignored); 7 failures in untouched files outside our 4 modules (`scripts_tests.rs:66` Windows `os error 206`, `screenshot_save.rs:122` + 2 `shot_browser_tests.rs` UNC canonicalization, and 3 live-Chrome tests of which `a_card_and_a_code_go_only_into_fields_made_for_them` and `a_page_that_changes_by_itself_can_be_captured` passed on sequential `--test-threads=1` rerun, while `direct_cdp::ops_input::tests::a_selector_does_not_reach_into_a_frame_an_observation_withholds` stopped at `navigation_failed`).
  - `NOT RUN: origin/goat2 base-commit rerun on Windows for those out-of-scope Windows/Chrome failures` (scope guard verified 0 edits to those modules).

## Cross-Model Pre-PR C4 Review

- **Round 1 (`codex` / `anthropic/claude-opus-5-6`, `reasoningEffort: "high"`, `runtimeMode: "full-access"`):** **APPROVE** on `999ece7cc51` (`0 P0`, `0 P1`, `2 P2`, `3 P3`).
  - Parity audit confirmed 195/219 original items token-identical and the remaining 24 + 7 consolidated helpers behavior-identical; exact write scope clean; largest file 655L.
  - Addressed P2-1 (explicit `NOT RUN:` for `#[cfg(unix)]` attachment tests on Windows), P2-2 (factual wording + `NOT RUN:` for base rerun on out-of-scope Windows failures), P3-1 (updated devlog status/review record), and P3-3 (tightened `aliases/tokens.rs` `is_member_name` to private `fn`).
  - P3-2 (`scripts/ratchets.json` ceiling `118 -> 113`) intentionally deferred to follow-up/train per exact write scope.
