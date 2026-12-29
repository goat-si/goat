# ACP Layer-0 Filesystem, Open-Paths, Home, and Aside-Skills Deduplication

## Goal
Consolidate Layer-0 filesystem, open-path, home-expansion, and Aside skill-frontmatter/account-selector primitives in `crates/goat2-engine-api`, deleting duplicated Unix-only `0600`/`0700` file writers, `/proc`+`lsof` walkers, `expand_home` clones, and Aside frontmatter/account helpers while closing Windows owner-only DACL gaps and preserving strict layer and file boundaries.

## Baseline & Audit Evidence
- Baseline commit: `4667088624a150dd9dbab2fc67f70f62e4787a85` (`origin/goat2`, 2026-12-29).
- Observed in code at baseline:
  1. `crates/goat2-engine-acp/src/agents/antigravity_disposable.rs` carried a 108-line copy of `crates/goat2-host-diagnostics/src/reclaim/in_use.rs`'s `/proc` + macOS `lsof` walker without the 256 MiB output cap, `unescape()`, or `/proc/self/mountinfo`.
  2. Unix-only `0600`/`0700` writers and symlink-free readers were duplicated across `crates/goat2-engine-acp/src/agents/antigravity_disposable.rs` (`create_private`, `read_mark`), `crates/goat2-engine-acp/src/agents/antigravity_auth/login_files.rs` (`is_real_dir_no_follow`, `read_regular_file_no_follow`, `write_atomic_private_file`), `crates/goat2-engine-acp/src/agents/antigravity_goat1_sign_in.rs` (`read_sign_in_file`, `open_private`, `write_new_private`), `crates/goat2-engine-acp/src/agents/antigravity_auth.rs:473-483` (`AntigravityProfile::prepare`), `crates/goat2-engine-acp/src/agents/grok_slots.rs` (`write_private_atomic`), and `crates/goat2-host-engines/src/providers/settings.rs` (`write_private_new`, `save_private_bytes`, `save_private_if_absent`), leaving Windows owner-only DACL gaps on Antigravity profile directories, tokens, adoption files, and provider config/secret saves.
  3. Four hand-rolled `expand_home` clones existed in `crates/goat2-engine-acp/src/agents/aside.rs`, `crates/goat2-engine-acp/src/agents/fx.rs`, `crates/goat2-engine-acp/src/agents/grok_slots.rs`, and `crates/goat2-host-engines/src/providers/settings.rs`, with inconsistent `\` and Windows `USERPROFILE`/`HOMEDRIVE`+`HOMEPATH` handling.
  4. `selected_account_id` and Aside skill frontmatter visibility checks were duplicated between `crates/goat2-host-skills/src/skills/aside.rs`, `crates/goat2-aside-acp/src/commands.rs`, and `crates/goat2-aside-acp/src/local_models.rs`; `local_models::open_below` also maintained its own `unsafe { libc::openat(...) }` loop instead of delegating to `goat2_engine_api::tool_media::anchored`.

## Decisions
- **`goat2_engine_api::open_paths` (`crates/goat2-engine-api/src/open_paths.rs`):** Lifted the hardened Linux `/proc` + `/proc/self/mountinfo` and macOS `/usr/sbin/lsof -Fpn` (`MAX_OUTPUT` 256 MiB cap, `unescape()`) walker with `#[cfg(not(any(target_os = "linux", target_os = "macos")))] -> None`. Kept `crates/goat2-host-diagnostics/src/reclaim/in_use.rs::open_paths()` returning `Some(BTreeSet::new())` on Windows because storage reclaim relies on rename failure for open handles on Windows, whereas `antigravity_disposable.rs` fails closed (`None`) on Windows. Removed test-only `parse_lsof` export and made `each_open` private after R1 review.
- **`goat2_engine_api::private_fs` (`crates/goat2-engine-api/src/private_fs.rs`):** Added `open_private_write` (sharing `open_private_existing_or_create` with `open_private_append`, with `O_NONBLOCK` on Unix), `is_real_dir_no_follow` (rejecting Windows reparse points/junctions via `is_link_or_reparse_point`), `read_regular_file_no_follow`, `write_private_atomic`, and `write_private_new` (create-if-absent via synced temp file + `hard_link`). Preserved checked parent-dir `sync_all()?` propagation in `crates/goat2-host-engines/src/providers/settings.rs::save_private_bytes` for WAL durability and migrated legacy 0-byte non-link `.goat1-sign-in.lock` files in `crates/goat2-engine-acp/src/agents/antigravity_goat1_sign_in.rs::open_adoption_lock` via `restrict_file`.
- **`goat2_engine_api::home::expand_home` (`crates/goat2-engine-api/src/home.rs`):** Added `expand_home_with` and `expand_home` handling `~`, `~/`, `~\`, extra leading slashes, and Windows `USERPROFILE`/`HOMEDRIVE`+`HOMEPATH` via `home_dir()`. Deleted the 4 hand-rolled copies; `settings.rs` re-exports `pub use goat2_engine_api::home::expand_home;` to keep out-of-scope callers in `goat2-host-engines` intact.
- **`goat2_engine_api::aside_skills` + `tool_media::anchored` (`crates/goat2-engine-api/src/aside_skills.rs`, `crates/goat2-aside-acp/src/local_models.rs`):** Extracted `selected_account_id`, `is_aside_hidden_frontmatter`, `is_aside_truthy`, and `is_aside_falsy`, keeping `builtin` vs `user`/`agents` roots intentionally disjoint. Note: `hidden`, `disabled`, and `siteSpecific` nested under keys other than `metadata` no longer hide user/agent skills (matching `goat2-aside-acp` semantics). Delegated `local_models::open_below` to `tool_media::anchored::{open_dir_at, open_file_at}` after canonicalizing and opening `home` directly (`O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`) so both macOS `/var` -> `/private/var` symlinks and search-only (`0711`/`0311`) parent directories continue working with zero `unsafe` in `local_models.rs`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/acp-dedup-layer0-fs-open-paths-home` | ACP Layer-0 fs/open-paths/home dedup lane | `goat2-engine-api` (`lib.rs`, `private_fs.rs`, `home.rs`, `open_paths.rs`, `aside_skills.rs`) + 13 scoped caller files + this devlog | `c1d59db4ce775fec088fa3a7726a1f75392826bb` (code tip, 2026-12-29; devlog committed on top) |

## Verification Proofs
All checks below observed fresh on `c1d59db4ce775fec088fa3a7726a1f75392826bb` (Linux x86_64):
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-api -p goat2-aside-acp -p goat2-host-skills -p goat2-host-diagnostics` -> PASS:
  - `goat2-engine-api`: 314 unit + 27 integration passed, 0 failed
  - `goat2-aside-acp`: 47 unit + 104 integration passed, 0 failed (includes `open_below_succeeds_under_search_only_parent_directory`)
  - `goat2-host-diagnostics`: 208 unit passed, 0 failed
  - `goat2-host-skills`: 202 unit passed, 0 failed, 1 ignored
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-acp --lib -- antigravity aside fx grok_slots` -> PASS (288 passed, 0 failed; includes `legacy_wider_empty_lock_file_is_migrated_to_private`)
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-engines --lib -- providers::settings` -> PASS (12 passed, 0 failed)
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-engine-api -p goat2-aside-acp -p goat2-host-skills -p goat2-host-diagnostics -p goat2-engine-acp -p goat2-host-engines -- -D warnings` -> PASS (0 warnings)
- `cargo fmt --all -- --check` -> PASS
- `pnpm check:ratchets` -> PASS (observed on `032ff08c4ace`; re-checked file line counts on `c1d59db4ce77`: `private_fs.rs` = 993 lines, `local_models.rs` = 992 lines, all 18 touched `.rs` files <= 1,000 lines, 0 lines in `crates/goat2-host-core/src`)
- `python3 scripts/check-layers.py --manifests` -> PASS (`80 crates, 0 without a layer, 0 layer violations`)
- `node scripts/check-discipline.ts 4667088624a150dd9dbab2fc67f70f62e4787a85 HEAD` -> PASS (`0 finding(s)`)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`
- Cross-model C4 pre-PR review (Codex `anthropic/claude-opus-5-6`, `high`, `runtimeMode: full-access`):
  - Round 1 on `032ff08c4ace`: `REQUEST_CHANGES` (0 P0, 1 P1 test-only `parse_lsof` export, 3 P2s: search-only parent dir in `open_below`, legacy Windows lock migration, `save_private_bytes` dir-sync error propagation).
  - Round 2 on `c1d59db4ce77`: `APPROVE` (0 P0, 0 P1, 0 P2; only non-blocking P3s recorded below).
- `NOT RUN:` Native Windows and macOS test/build runs (e.g., Windows `owner_acl` DACL tests, macOS `/usr/sbin/lsof` live probe); Linux CI/host verified Linux paths and `cfg(windows)`/`cfg(target_os = "macos")` code was audited by review.
- `NOT RUN:` Full workspace `cargo test --workspace` (scoped 6-crate test + clippy verification ran instead per worktree/resource discipline).

## Open Gaps
Non-blocking P3 follow-ups from C4 review R2 (fix-forward):
1. Return the parent-dir sync result directly from `private_fs::write_private_atomic` (or add a checked variant) so `settings::save_private_bytes` avoids a second directory fsync and cannot miss a single-report Linux writeback error.
2. Tighten `open_adoption_lock` legacy migration on Unix to apply `fchmod` through a no-follow handle rather than `restrict_file(path)`.
3. Add regression tests for FIFO refusal in `open_private_write` and folder-sync error propagation in `save_private_bytes`, and run the Windows `legacy_wider_empty_lock_file_is_migrated_to_private` test in Windows CI.
4. Remaining similar helpers outside this lane's write scope (`goat2-engine-claude/src/launch/parse.rs`, `goat2-engine-codex/src/state_volume.rs`, `usage_ledger/types.rs`, `reclaim/areas.rs`) can be consolidated in follow-up lanes.
