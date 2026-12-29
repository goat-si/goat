# Memory & Discord Rust Monolith Splits

## Goal

Decompose 4 remaining >1,000-line production Rust monoliths (5,053 total lines) in `goat2-host-memory` and `goat2-host-channels` into focused `<= 1,000`-line submodules, eliminate intra-module copy-paste duplication cleanly, clear all 4 files from the `rust-file-lines-over-1000` ratchet, and preserve 100% of external imports/re-exports and all security, memory-privacy, and Discord-gateway invariants without modifying any external crate or `crates/goat2-host-core/src`.

## Baseline & Audit Evidence

- **Baseline commit:** `4bc33b8cce2` (`origin/goat2`, 2026-12-29)
- **Observed baseline line counts (`wc -l`):**
  - `crates/goat2-host-memory/src/memory/dream/recovery.rs`: 1,297 lines
  - `crates/goat2-host-memory/src/memory/recall/enrich.rs`: 1,212 lines
  - `crates/goat2-host-channels/src/discord_passive/client.rs`: 1,317 lines
  - `crates/goat2-host-channels/src/discord/gateway.rs`: 1,227 lines
  - Total: 5,053 lines
- **Observed allowlist audit (`rg` across `scripts/`, `.github/`, `package.json`):** 0 allowlist entries pin any of the 4 target files.
- **Identified intra-module duplication (inferred from reading baseline files on `4bc33b8cce2`):**
  1. `memory/dream/recovery.rs`: duplicated tombstone/archive context loading, `cleanupMigration` non-L1 claim collection, and 3-gate L1 validation (`MemoryTrustGate`, `AntiWipeoutGuard`, claim-level diff gate) + `prepare_history_archival` + `FamilyWrite` construction across `drain_pending_l1_for_auto_apply` and `approve_pending_l1_inner`, plus repeated symlink-safe relative file reading in `recover_incomplete_dreams_inner`.
  2. `memory/recall/enrich.rs`: 3-way duplicated markdown body line scanner (`provenance: unverified` suppression, `## Heading`/`## History` tracking, episodic comment metadata & explicit date parsing) across `find_virtual_semantic_match_in_shard`, `enrich_line_at`, and `find_matching_section_lines`, plus 6 repeated `RecalledChunk` shared-scope struct literals.
  3. `discord_passive/client.rs`: duplicated HTTP send + status/header/body read + token-redacted error classification between `fetch_messages_after` and `post_confirmed_reply`, plus 637 lines of inline `#[cfg(test)]` suite.
  4. `discord/gateway.rs`: duplicated attachment parsing and display-username resolution across `parse_message_create` and `parse_interaction_create`, 4x duplicated bounded `BTreeMap` eviction, and duplicated cached guild/channel name hydration across `MessageCreate` and `InteractionCreate`.

## Decisions

1. **Cohesive submodule layout (all prod files `<= 538` lines, all files `<= 604` lines):**
   - `crates/goat2-host-memory/src/memory/dream/recovery.rs` (44L) -> `recovery/{staging.rs (527L), l1_store.rs (241L), l1_apply.rs (538L)}`
   - `crates/goat2-host-memory/src/memory/recall/enrich.rs` (281L) -> `enrich/{scope.rs (300L), scan.rs (284L), episodic.rs (355L)}`
   - `crates/goat2-host-channels/src/discord_passive/client.rs` (255L) -> `client/{types.rs (225L), protocol.rs (265L), tests.rs (604L)}`
   - `crates/goat2-host-channels/src/discord/gateway.rs` (220L) -> `gateway/{parser.rs (442L), state.rs (333L), runner.rs (220L)}`
2. **Single-source-of-truth helpers:**
   - `dream/recovery`: `load_pending_l1_verification_context`, `validate_and_prepare_pending_l1`, `PreparedPendingL1::into_family_write`, and `read_staged_rel_file`.
   - `recall/enrich`: `BodyLineState` (single source of truth for `provenance: unverified` suppression and heading/history/comment/date tracking across all 3 scanners) and `build_shared_chunk`.
   - `discord_passive/client`: `DiscordPassiveClient::execute_request` preserving exact caller-specific error labels and definite-not-sent vs ambiguous error separation.
   - `discord/gateway`: `parse_attachment`, `resolve_display_username`, `non_empty_trimmed_str`, `insert_bounded`, and `fill_cached_names`.
3. **Zero external surface changes:** Every previously public and parent-visible item remains reachable at its original module path (`pub(in super::super)` / re-exports at the root module); 0 external crates or sibling modules edited.
4. **Do not touch `scripts/ratchets.json`:** Keep write scope strictly within the 4 monoliths, their submodules, and this devlog.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/memory-discord-monolith-splits` | memory-discord-monolith-splits lane | `dream/recovery*`, `recall/enrich*`, `discord_passive/client*`, `discord/gateway*`, devlog | `0c9ca854038` (code split, 2026-12-29) + devlog commit |

## Verification Proofs

All commands below were observed on code commit `0c9ca854038` (base `4bc33b8cce2`):

- `scripts/disk-preflight.sh` -> observed `disk-preflight: ok, 242 GB free` (machine readiness check noted sandbox lacks optional `kache` / system `libssl-dev`; `cargo` builds and tests succeeded cleanly using workspace dependencies).
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-memory -p goat2-host-channels` -> **PASS** (`572 passed` + `1 passed` + `3 passed` in `goat2-host-channels`; `471 passed`, `1 ignored` in `goat2-host-memory`; 1,047 total passed, 0 failed).
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo clippy --locked --all-targets -p goat2-host-memory -p goat2-host-channels -- -D warnings` -> **PASS** (0 warnings, 0 errors).
- `cargo fmt --all -- --check` -> **PASS** (exit 0, 0 formatting diffs).
- `pnpm check:ratchets` -> **PASS** (`rust-file-lines-over-1000` lowered to `113 / 118`, confirming all 4 monoliths cleared; all sub-checks and ratchets pass).
- `python3 scripts/check-layers.py --manifests` -> **PASS** (`80 crates, 0 without a layer, 0 layer violations`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> **PASS** (`discipline: 0 finding(s)`).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> **PASS** (`0`).
- `git diff --stat origin/goat2 -- crates/goat2-host-core/src | wc -l` -> **PASS** (`0`).
- Cross-Model Pre-PR C4 Review (Round 1, Codex `anthropic/claude-opus-5-6`, `high`) -> **PASS** (`0 P0/P1 findings`, `0 P2 findings`, 1 optional P3 noted below).
- **NOT RUN:** Whole-workspace `cargo test --workspace` (scoped to changed crates `goat2-host-memory` and `goat2-host-channels` per lane brief; full CI covers workspace).

## Open Gaps

- **P3 (optional, fix-forward):** In `crates/goat2-host-memory/src/memory/dream/recovery/l1_apply.rs`, `validate_and_prepare_pending_l1` re-checks that `target_path` is `MEMORY.md` or `USER.md` after both callers already validate it prior to `service.read_file`, leaving the `NonL1Path` arms unreachable. Harmless defensive guard; can be tightened in a future pass by passing a validated path type.
