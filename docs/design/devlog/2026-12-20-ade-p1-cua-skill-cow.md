# Devlog: ADE P1 Desktop CUA v0.79.2 Wiring, Builtin Skill Claim Drift Gate, and Worktree CoW Template Seeding

- **Date**: 2026-12-20
- **Branch**: `feat/ade-cua-v0792-wiring-skill-claims-cow-worktree`
- **Base**: `origin/goat2` (`a83b2e181117288789f6011d8406360c98ea633a`)
- **Work Class**: C4 (Desktop CUA security/denylist boundaries, contract verification gate, git worktree filesystem seeding)

## 1. Summary & 4-Layer Vertical Wiring

| Slice | Layer 1: Contract / Source | Layer 2: Policy / Negotiation | Layer 3: Host / Engine Seam | Layer 4: Verification |
|---|---|---|---|---|
| **1. `v0.79.2-goat.1` CUA Wiring (`crates/goat2-host-cua`)** | `vendor/cua-driver-contract/src/{rich_paste,notifications,inputs}.rs` | `cua/capabilities.rs`: fail-closed semver (`>= 0.79.2-goat.1`) + live `tools/list` schema negotiation (`DriverCapabilities`), 1 MiB rich-paste validation & fail-closed `restore_clipboard` rejection with zero payload echo, notification TOCTOU tuple checks + `app_id`/`app_name` hard denylist & arrival-oracle suppression, `auto_settle` + `scroll_calibration` safe normalization, additive opt-in manifest helper leaving default `ALLOWED_TOOLS`/`EXCLUDED_TOOLS` untouched | `cua/driver/capabilities.rs` (`CuaDriver::tool_supported`, `probe_capabilities`, `clipboard_write_rich`, `list_notifications`, `wait_notification`, `notification_action`, `dismiss_notification`), `cua/driver/launch.rs` (read-only allow for `list_notifications`/`wait_notification`), `cua/engine/v0792_capabilities.rs` (full CUA host gate stack + bounded `wait_notification` clamp), `cua/engine/driver_adapters.rs` (capability-gated `SettleVia::try_native_settle`). `crates/goat2-host/src`: +0 lines. | `cua/capabilities_tests.rs` (6 unit + in-memory MCP `CuaDriver` tests) + `cua/manifest/tests.rs` (14 tests) |
| **2. Builtin Skill Claim Drift Gate (`crates/goat2-host-skills`)** | Built-in `computer-use` (`HostOsProfile::ALL`) and `phone-use` `SKILL.md` + cores vs production Rust/JS contract sources (`goat2-host-cua`, `goat2-host-screen`, `goat2-phone`, `goat2-screen-cell/src/prelude.js`, `goat2-host-mcp-catalog/src/{registry.json,catalog/*.json}`, `goat2-contracts`, `goat2-host-device`, `goat2-host-mcp-dispatch/src/core/mcp_ops`, `vendor/cua-driver-contract`) | Test-only production source extractor stripping `*_tests.rs`, `#[cfg(test)]` blocks, and comments; structured MCP catalog JSON parsing (`path`/`name`/`aliases` only, never guide prose); `prelude.js` surface method parser | `crates/goat2-host-skills/src/skills/builtin/skill_claim_tests.rs` wired from `skills/builtin.rs` (zero new Cargo deps; layer=2 intact) | `skills::builtin::skill_claim_tests` (3 tests incl. negative self-test rejecting injected drifted codes/tools/methods) + full `skills::builtin` (28 tests) |
| **3. Whole-Worktree CoW Template Seeding (`crates/goat2-host-worktree`)** | Git `--no-checkout` worktree creation + OS CoW primitives (macOS APFS `clonefile(..., CLONE_NOFOLLOW)`, Linux `FICLONE` ioctl `0x4004_9409` with `O_NOFOLLOW \| O_EXCL`) | `worktree/cow_seed.rs`: `CowCloner` + `OsCowCloner`, non-blocking `flock` on `<git_common_dir>/goat2-cow-template.lock`, `--show-toplevel` resolution, bare/sparse/submodule/hook/commit-match/cleanliness (`--ignored=matching`) eligibility checks, pure-clean top-level clone vs tracked-only `ls-files -z` clone (with truncation fail-closed, never cloning `.git`, `target/`, `node_modules/`, or `.env`), post-child dir-mode application (`0o555`-safe), post-seed TOCTOU re-check + `read-tree HEAD` + `update-index -q --refresh` + clean `status` proof, `0o555`-safe non-`.git` purge + `checkout --force HEAD` rollback with `CowFallbackCheckoutConfig` (`checkout.workers`, env, stall, log) | `worktree/create.rs` (`create_worktree_cancellable` hook using `--no-checkout` + `execute_cow_seed_or_fallback` when eligible, leaving `create.rs` < 1000 lines) | `worktree/cow_seed_tests.rs` (4 integration tests covering CoW pure/ignored success, unsupported FS fallback, TOCTOU rollback, dirty/sparse/locked/commit-mismatch/hook bypasses, subdir toplevel resolution, and `0o555` read-only dir clone/purge) + `worktree` `create_` tests (5 tests) |

## 2. Independent A-Gate Review Incorporation

An independent `antigravity/gemini-4-neon` (`thought_level: "high"`) A-Gate review returned `APPROVE_WITH_MODIFICATIONS` with 7 P0 refinements, all incorporated prior to Phase B:
1. Fail closed on `RichPasteRequest.restore_clipboard == true` since `ClipboardWriteRichInput` (`deny_unknown_fields`) carries no clipboard-restore field.
2. Probe exact live `tools/list` properties for `auto_settle` (`wait_for_window_settle` / `auto_settle`) and `scroll_calibration` (`by` + `amount` + advertised calibration param), never injecting unadvertised keys.
3. Enforce notification denylist across both `app_id` and `app_name`, fail closed on unattributed notifications for mutating ops and read filtering, refuse excluded `app_id` filters pre-dispatch, and clear both `matched` and `notification` on `WaitNotificationOutput` when excluded.
4. Enforce the full CUA engine security gate stack (`plan_mode`, `enabled`, `emergency_stop`, `session_lock`, `secure_input_active`, `remote_proxy_guard`, `live_control_state`, `pause`, `unconfirmed_stop_fence`, `--read-only`, secret-free audit) and tightly clamp `wait_notification.timeout_ms`.
5. Parse structured `"path"` / `"name"` / `"aliases"` across both `registry.json` and `catalog/*.json` without scanning `"guide"` prose.
6. Clone top-level entries (skipping `.git`) into `--no-checkout` worktrees on macOS (avoiding `EEXIST`), and classify ignored files via `--ignored=matching` so ignored build dirs and `.env` files are never cloned.
7. Purge all non-`.git` entries in the new worktree before `git checkout --force HEAD` on any CoW failure, TOCTOU template drift, or post-seed index/status mismatch.

## 3. Independent C-Gate Review Findings & Fixes

An independent `antigravity/gemini-4-neon` (`thought_level: "high"`) C-Gate review identified 4 P1 defects, all resolved and re-verified:
1. **P1-1 (`v0792_capabilities.rs`)**: Re-verified all synchronous host safety gates (`is_enabled`, `is_emergency_stopped`, `is_session_locked`, `is_secure_input_active`, `pause`, `--read-only`, `live_control_state` across both non-empty `app_id` and `app_name`, `unconfirmed_stop_fence`, `!driver.is_connection_lost()`) AFTER acquiring `self.inner.lock()`, recomputed `wait_notification` remaining time post-lock, and wrapped all 5 driver calls in `tokio::time::timeout_at(ctx.deadline, ...)`.
2. **P1-2 (`cow_seed.rs` + `create.rs`)**: Added `CowFallbackCheckoutConfig` forwarding `checkout.workers`, `env` (`GIT_PROGRESS_DELAY=0`, `GOAT_WORKTREE_SETUP=0`), `WORKTREE_ADD_STALL`, and `on_line` into fallback `git checkout --force HEAD` plus stall timeouts on `ls-files`/`read-tree`/`update-index`/`status`, and failed closed on `stdout_truncated || stdout_unfinished` from `ls-files -z`.
3. **P1-3 (`cow_seed.rs`)**: Resolved `git rev-parse --show-toplevel` at the top of `plan_cow_seed` so subdirectory `cwd` invocations never miss root `.gitmodules` or relative `core.hooksPath` hooks or seed a subdirectory as worktree root.
4. **P1-4 (`cow_seed.rs`)**: Applied directory mode bits AFTER populating child entries in `clone_dir_walk`, and added `make_dir_tree_removable` (`mode | 0o700` without following symlinks) before `fs::remove_dir_all` in `purge_worktree_except_git` so `0o555` read-only directories clone and roll back cleanly.

## 4. Verification Results

- `cargo fmt --check`: PASS
- `cargo clippy --locked -p goat2-host-cua -p goat2-host-skills -p goat2-host-worktree --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo test --locked -p goat2-host-cua capabilities`: 6 passed, 0 failed
- `cargo test --locked -p goat2-host-cua manifest::tests`: 14 passed, 0 failed
- `cargo test --locked -p goat2-host-skills skills::builtin`: 28 passed, 0 failed (incl. 3 `skill_claim_tests`)
- `cargo test --locked -p goat2-host-worktree cow_seed_tests`: 4 passed, 0 failed
- `cargo test --locked -p goat2-host-worktree create_`: 5 passed, 0 failed
- `pnpm check:ratchets`: PASS (0 regressions; `crates/goat2-host/src` diff = +0 lines; all touched files < 1000 lines)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings)
