# E1: Rust SSOT Deduplication & 9 Monolith Splits (`goat2-contracts`, `goat2-client-core`, `goat2-client-ffi`, `goat2-thread-store`)

## Goal
Eliminate ~650–900 net lines of duplicated Rust SSOT logic across `goat2-contracts`, `goat2-client-core`, `goat2-client-ffi`, and `goat2-thread-store`, and split all 9 `>1,000L` Rust monoliths cleanly below 1,000 lines while preserving 100% of wire, TypeScript, JSON Schema, UniFFI ABI, privacy/redaction, and parity invariants.

## Baseline & Audit Evidence
- Baseline commit: `4bc33b8cce` (`goat2` branch, 2026-12-29).
- Observed baseline monolith line counts:
  - `crates/goat2-client-ffi/src/row_batch_ffi.rs`: 2,637L -> split into `row_batch_ffi.rs` (82L) + `row_batch_ffi/{types,convert,bounds,json_decode,handles,tests}.rs` (max 452L).
  - `crates/goat2-client-core/src/projection/projector.rs`: 1,982L -> split into `projector.rs` (607L) + `projector/{types,streams,reconcile}.rs` (max 517L).
  - `crates/goat2-contracts/src/settings.rs`: 1,918L -> split into `settings.rs` (712L) + `settings/{types,validators,file_decode,tests}.rs` (max 467L).
  - `crates/goat2-contracts/src/subscribe/client_frame_providers_bots.rs`: 1,669L -> delegator (9L) + `client_frame_bots_mcp.rs` (865L) + `client_frame_providers.rs` (811L).
  - `crates/goat2-contracts/src/project.rs`: 1,403L -> split into `project.rs` (572L) + `project/{icon,receipt,goat_file,tests}.rs` (max 262L).
  - `crates/goat2-client-core/src/projection/reducer.rs`: 1,172L -> split into `reducer.rs` (344L) + `reducer/{batch_work,commit}.rs` (max 435L).
  - `crates/goat2-contracts/src/subscribe/client_frame_thread_edits_memory.rs`: 1,168L -> delegator (9L) + `client_frame_thread_edits.rs` (617L) + `client_frame_memory.rs` (559L).
  - `crates/goat2-contracts/src/subscribe/host_frame_status.rs`: 1,025L -> `host_frame_status.rs` (146L) + `host_frame_status_parts/{mod,host_status,phones_alerts}.rs` (max 754L).
  - `crates/goat2-client-ffi/src/domains_parity_ffi/artifacts.rs`: 1,002L -> split into `artifacts.rs` (604L) + `artifacts/{types,tests}.rs` (max 229L).
- Observed SSOT deduplications (`-794` net Rust lines: `+11,408 / -12,202` across 59 Rust files; 0 lines in `crates/goat2-host-core/src`):
  - `crates/goat2-client-core/src/domains/usage_queue/wire_repo_url.rs` (224L -> 24L): delegates directly to `goat2_contracts::workspace::{HttpsRepoUrl, GithubRepoSlug}` (`into_string` added in `crates/goat2-contracts/src/workspace.rs`).
  - `crates/goat2-contracts/src/silence.rs` (new, Layer 0): single canonical silent-marker / no-reply placeholder grammar (`BOT_NO_REPLY_HOLD_MAX_BYTES = 64`, `NO_REPLY_PHRASES`, `is_silent_marker_text`, `is_exact_silent_marker`, `unwrap_whole_code_marker`, `unquote_marker`, `normalize_no_reply_core`, `is_whole_placeholder`, `could_be_silent_prefix`, `could_be_no_reply_phrase_prefix`, `could_be_code_wrapped_prefix`, `could_be_quoted_marker_prefix`, `could_be_placeholder_short_prefix`), consumed by both `crates/goat2-client-core/src/mobile_ui_contracts/feed_rules.rs` and `crates/goat2-thread-store/src/fold/silence.rs`.
  - `crates/goat2-client-core/src/domains/usage_queue/wire_helpers.rs` (new): unified `insert_opt_machine` across `wire_thread_queue.rs`, `wire_subscriptions.rs`, and `wire_vcs_memory.rs`.
  - `crates/goat2-client-core/src/text_util.rs` (new): unified `hex_nibble`, `decode_hex_pair`, and `truncate_utf8` across `links/parser.rs`, `diagnostics/redact_common.rs`, `domains/memory/mutations.rs`, `notifications/privacy.rs`, and `goat2-client-ffi/src/pen_pairing_ffi/link_parser.rs`.
  - `crates/goat2-client-ffi/src/domains_parity_ffi/live_view_input.rs`: replaced 60-line `FfiLiveViewInputAction::fmt::Debug` copy with zero-secret-clone delegation to `LiveViewInputAction::fmt::Debug`.
  - `crates/goat2-client-ffi/src/pen_http_media_ffi/spill_common.rs` (new): unified `ensure_active`, `build_progress_throttler`, `catch_unwind_result`, `catch_unwind_lock_or`, `run_locked_with_progress`, and `cancel_with_progress` (preserving lock-drop-before-drain invariant) across `spill_source.rs` and `spill_sink.rs`.
  - `crates/goat2-client-ffi/src/row_batch_ffi/convert.rs`: macro-deduplicated all 48 `impl From<...>` bridges while keeping all `#[derive(..., uniffi::Record|Enum|Error)]` types as plain top-level declarations in `row_batch_ffi/types.rs`.
  - `crates/goat2-contracts/src/project.rs`: deduplicated `UnknownProjectIcon` and `UnknownProjectReceiptError` `ts_rs::TS` + `schemars::JsonSchema` impls via `impl_unknown_tagged_map_schema!`, plus shared `is_valid_digest` / `has_valid_receipt_outcome` in `project/receipt.rs`.
  - `crates/goat2-contracts/src/settings/validators.rs`: deduplicated `dream_authorized_providers::is_instance_id` to reuse `provider_order::is_instance_id`.

## Decisions
- Keep macro entry-point names `client_frame_providers_bots!`, `client_frame_thread_edits_memory!`, and `host_frame_status!` unchanged so callers outside write scope (`client_frame_secret_intake.rs`, `client_frame_thread_lifecycle.rs`) require zero edits and variant order stays 100% identical.
- Declare `wire_helpers` via `#[path = "wire_helpers.rs"]` in `wire_thread_queue.rs` and `spill_common` via `#[path = "spill_common.rs"]` in `spill_source.rs` to respect the exact write scope (avoiding edits to `domains/usage_queue/mod.rs` and `pen_http_media_ffi.rs`).
- Leave two remaining out-of-scope duplicates (`crates/goat2-client-core/src/composer/attachments.rs:346` `hex_nibble` and `crates/goat2-client-core/src/pipeline/runtime/mod.rs:603` `truncate_utf8`) untouched per the strict write-scope boundary and record them as follow-ups.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/client-core-contracts-ffi-ssot-and-splits` | E1 lane | `goat2-contracts`, `goat2-client-core`, `goat2-client-ffi`, `goat2-thread-store` SSOT dedup + 9 splits | based on `4bc33b8cce` (2026-12-29); PR opened (Stage 1, not merged) |

## Verification Proofs
All observed directly on the working tree (final tip verified before push):
- Free disk preflight: 369.8 GB free (`>= 40 GB` floor); `.dSYM` count: `0`.
- `rustfmt --edition 2024 --check` across all 59 modified/new `.rs` files -> exit 0 (note: `cargo fmt --all` hits Windows `os error 206` command-line length limit across 80 crates; all 59 touched files verified with `rustfmt --edition 2024 --check`).
- `cargo clippy --locked --all-targets -p goat2-contracts -p goat2-client-core -p goat2-client-ffi -p goat2-thread-store -- -D warnings` -> exit 0, 0 warnings.
- `cargo test -j 2 --locked -p goat2-contracts --test generated` -> exit 0, 7/7 passed (`generated_artifacts_are_current` ok: 0 missing, 0 stale, 0 changed).
- `cargo test -j 2 --locked -p goat2-contracts --lib` (post-review doc-comment fix in `workspace.rs`) -> exit 0, 304/304 passed.
- `cargo test -j 2 --locked --no-fail-fast -p goat2-contracts -p goat2-thread-store -p goat2-client-core` + `cargo test -j 2 --locked --no-fail-fast -p goat2-client-ffi --tests` -> 3,493 passed across 323 test suites (`goat2-contracts`, `goat2-client-core`, `goat2-thread-store` 100% green after fixing the `GoatProjectFile::schema` doc-link string; all touched `goat2-client-ffi` modules green). Pre-existing Windows-only failures in untouched files:
  - `goat2-client-ffi --lib`: 7 pre-existing Windows-only failures in `cache_shell_ffi/tests.rs` (1), `pen_http_media_ffi/http_tests.rs` (1), and `pen_http_media_ffi/records.rs` (5, read-only file sync permission denied on Windows).
  - `goat2-client-ffi --test bindgen`: Swift/Kotlin bindings generated deterministically; 1 pre-existing Windows path-separator assertion (`expo/modules/...` vs `expo\modules\...`).
- `pnpm check:ratchets` (with `NODE_OPTIONS=--experimental-strip-types` on Node 22.14 and Python 3.13) -> exit 0; `rust-file-lines-over-1000`: `108 / 118` (all 9 target monoliths cleared).
- `python scripts/check-layers.py --manifests` -> `check-layers: ok, 80 crates, 0 without a layer, 0 layer violations`.
- `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`.
- Independent Cross-Model C3 Review (Round 1, Codex `anthropic/claude-opus-5-6`, `reasoningEffort: high`, `full-access`): **`APPROVE`**, 0 P0 / 0 P1; fixed P2 `workspace.rs:131` restored doc comment line on `HttpsRepoUrl::components`.
- `NOT RUN:` `cargo fmt --all -- --check` (blocked on Windows by `os error 206` 32 KiB command-line length limit; replaced by `rustfmt --edition 2024 --check` on all 59 touched `.rs` files; Linux/macOS CI will run full `cargo fmt --all -- --check`); `scripts/disk-preflight.sh` (POSIX shell script checked via Windows disk free-space equivalent: 369.8 GB free, 0 `.dSYM`); `pnpm check:parity` / TypeScript test suite (no TS files modified).

## Open Gaps
- P2 (out of E1 write scope): `crates/goat2-client-core/src/composer/attachments.rs:346` (`hex_nibble`) and `crates/goat2-client-core/src/pipeline/runtime/mod.rs:603` (`truncate_utf8`) can be pointed at `crate::text_util` in a small follow-up.
- P3 (out of E1 write scope): `wire_helpers` and `spill_common` can optionally be moved to parent module declarations in `domains/usage_queue/mod.rs` and `pen_http_media_ffi.rs` in a follow-up.
- Stage 1 Batch/Train policy: PR is intentionally NOT merged; awaiting Stage 1 Fast CI and `[GOAT2GOAT]` batch merge via `ci:train`.
