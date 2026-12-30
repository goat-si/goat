# 2026-12-29 — Cloud Drivers Shared Helpers (Audit D Lane D6)

- **Branch:** `feat/cloud-drivers-shared-helpers`
- **Base:** `origin/goat2` (`52ab93e2ca`)
- **Work Class:** C4 (Vault fence allowlists, spawn-guard allowlists, provider env scrub isolation, pre-paid `may_send()` guards, per-provider branch policies)

## Goal

Eliminate cross-provider coupling in `crates/goat2-host-cloud/src/drivers/` where `claude`, `antigravity`, and `grok` imported general shared helpers directly from `drivers/codex/*`, moving those helpers into a neutral `drivers/shared/{mod,access,cli,input,reservation}.rs` module without weakening any provider-specific security boundary or breaking read-only allowlists.

## Changes

- Added `crates/goat2-host-cloud/src/drivers/shared/`:
  - `mod.rs`: neutral shared module wiring (`access`, `cli`, `input`, `reservation`, and Unix `testkit`).
  - `access.rs` & `access_tests.rs`: moved verbatim from `drivers/codex/access{,_tests}.rs` (`may_cost`, `only_linux`, `only_one`, `Tools`, `Facts`, `Branch`, `default_branch_only`).
  - `cli.rs`: moved provider-neutral CLI helpers (`missing`, `not_prepared`, `Scratch`, `write_repository`, `address`, `command`, `Group`, `spawn`, `Output`, `RunError`, `run`, `run_keeping`, `run_for_work`, `forget`) and, inline, the Windows process-tree/scratch tests from `drivers/codex/cli{,_windows_tests}.rs`.
  - `input.rs`: moved `not_reported`, `model_of`, `effort_of`, `with_levels`, `not_offered` out of `drivers/codex.rs`.
  - `reservation.rs`: extracted generic `ReservationTable<P = ()>` + `Reserved<P = ()>` + `SessionKey` + `session_key`.
  - `kit_tests.rs`: moved provider-neutral test harness out of `drivers/codex/kit_tests.rs`.
- Rewired all drivers onto `drivers/shared::*`:
  - `drivers/mod.rs`: registered `mod shared;`.
  - `drivers/codex.rs`, `drivers/codex/cli.rs`, `drivers/codex/cli_windows_tests.rs`, `drivers/codex/follow.rs`, `drivers/codex/tests.rs`: removed moved files (`codex/access.rs`, `codex/access_tests.rs`, `codex/kit_tests.rs`), rewired onto `drivers/shared::*`. `codex/follow.rs` uses `ReservationTable<Arc<Turn>>` with strict lock order `RESERVED -> TURNS` (never held across `.await`).
  - `drivers/claude.rs`, `drivers/claude/start.rs`, `drivers/claude/terminal.rs`, `drivers/claude/tests.rs`: rewired onto `drivers/shared::*` (0 `codex` imports).
  - `drivers/antigravity.rs`, `drivers/antigravity/tests.rs`: rewired onto `drivers/shared::*` with its own isolated `ReservationTable` (0 `codex` imports).
  - `drivers/grok/mod.rs`, `drivers/grok/program.rs`, `drivers/grok/program_tests.rs`, `drivers/grok/send.rs`: rewired onto `drivers/shared::*` (0 `codex` imports).

## C4 Security & Extensibility Invariants Preserved

1. **Separate provider env scrub lists:** `claude.rs::foreign`, `grok/program.rs::foreign`, `grok/program.rs::quiet_git`, `shared/access.rs::Tools::git`, and `codex/cli.rs::codex` remain completely separate; `shared/cli.rs::command` retains only the exact common `scrub_inherited_env_for_provider(&mut command, &[])` + `remove_inspector_node_options` scrub.
2. **Per-provider branch policy:** Codex, Claude, and Antigravity continue enforcing `default_branch_only(&facts)?`; Grok continues accepting non-default branches via `grok/send.rs::Checkout::make`.
3. **Pre-paid `may_send()` guards:** Every paid request in Codex, Claude, Antigravity, and Grok keeps `call.may_send()?` immediately before launch/send.
4. **Read-only allowlists preserved:** `crates/goat2-host/tests/vault_fence_starts.rs` pins `("goat2-host-cloud/src/drivers/codex/cli.rs", 1, Asks)` and `scripts/lib/spawn-guard-allowlist.ts` pins `"crates/goat2-host-cloud/src/drivers/codex/cli.rs": { maxMatches: 1 }`. The two minimal primitives (`new_command` with `.no_console_window()` and `spawn_fenced` via `fenced_start::fenced_like(...).spawn()?`) stay pinned in `drivers/codex/cli.rs` and are invoked only by `drivers/shared/cli.rs`, keeping all allowlists 100% green with zero edits outside write scope. Follow-up PR can move those 2 primitives into `drivers/shared/cli.rs` alongside the allowlist updates.
5. **Replacement check:** `codex/access.rs`, `codex/access_tests.rs`, and `codex/kit_tests.rs` deleted; 0 duplicate/shadow helpers in `drivers/codex/*`; 0 imports from `drivers/codex` across `claude`, `antigravity`, `grok`, and `devin`.

## Verification (first head, `a87ed2e4b1`, Windows)

- Disk preflight: `344.6 GB` free on `C:`.
- `git grep -n 'codex' -- crates/goat2-host-cloud/src/drivers/{claude.rs,claude/,antigravity.rs,antigravity/,grok/,devin/}`: 0 matches (exit 1).
- `rustfmt --edition 2024 --check` on all `crates/goat2-host-cloud/src/drivers/**/*.rs`: exit 0.
- `cargo test --locked -p goat2-host-cloud`: 222 passed, 0 failed.
- `cargo clippy --locked --all-targets -p goat2-host-cloud -- -D warnings`: 0 warnings, exit 0.
- `cargo test --locked -p goat2-host --test vault_fence_starts`: `every_program_start_has_a_reason` passed (1/1).
- `pnpm check:ratchets`: exit 0 (`unlocked-spawns-and-pipes` 0/0, `windows-visible-child` 0/0, `production-pre-exec` 0/0, `suppression-without-reason` 0/0, `crate-layer-violations` 0/0).
- `py scripts/check-layers.py --manifests`: ok, 80 crates, 0 without a layer, 0 layer violations.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 finding(s).
- `.dSYM` count under `target/`: `0`.
- `crates/goat2-host-core/src` lines touched: `0`.
- Every modified/new `.rs` file <= 1,000 lines (largest touched: `codex/tests.rs` 775 lines; largest modified prod file: `grok/send.rs` 654 lines; largest new file: `shared/cli.rs` 315 lines).
- Cross-model C3/C4 pre-PR review (`codex` / `anthropic/claude-opus-5-6`, `high`, `full-access`, R1): **0 P0/P1 findings — APPROVED** (addressed optional P3 `Entry` simplification in `shared/reservation.rs`).
- `NOT RUN:` Unix-only `#[cfg(unix)]` / `#[cfg(all(test, unix))]` compilation and test execution (local host is Windows; verified by static review and covered by Linux/macOS CI in `ci:train`).

## Refresh onto `4ce5e85045a` (2026-12-31)

- `origin/goat2` merged forward without conflicts. No file that `goat2` deleted came back.
- `shared/cli_windows_tests.rs` is inlined into `shared/cli.rs`. `codex/cli_windows_tests.rs` uses its `git` helper.
- The unit tests this branch had added to `shared/input.rs` and `shared/reservation.rs` are removed. The Codex, Claude and
  Antigravity driver tests cover the same behaviour, but only on Unix. The Codex effort test now also
  refuses a model name with a control character.
