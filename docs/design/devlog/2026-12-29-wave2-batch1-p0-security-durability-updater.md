# Wave 2 Batch 1 P0 Fixes — JSON Smuggling, Windows Pipe/Secret Parity, SQLite Corruption Recovery & Updater Rollback

## 2027-01-01 carry of #7871

The original lane notes below describe `374072d2769cf227b0de6328ea3baf591a3510c5`. Its review and tests apply to that commit. The replacement branch `carry/pr-7871-security-sqlite-updater-v2` starts at `bccea66027f51c224143ebcd2956177bbbbfa0f3`.

- Keep the shared JSON checks in connector scope, the gateway and peer proxy. Exercise restricted and unrestricted requests through the existing loopback gateway and check that refused bodies never reach the fake upstream.
- Preserve Windows pipe validation and the pinned operation key path. The host remains in its configured runtime mode.
- Keep the split schedule store and put recovery coverage in `crates/goat2-host-ports/src/scheduled_tasks/store/tests.rs`. Both normal and recovery opens set the 4 MiB journal limit. Memory sync keeps the 64 MiB limit, memory temp storage, disabled mmap and six cached statements with the original PR’s full synchronous writes.
- Keep the previous app until boot confirmation. `apps/desktop/src/updates/updaterRollbackAndCancel.ts` owns cancellation and the rollback parts of both helpers. The generated scripts matched the original PR byte for byte. GOAT 1 at `916b5ccc1b2`, `apps/desktop/src/electron/ElectronUpdater.ts:206-215`, delegates installation to Electron.
- On Linux, `node --test apps/desktop/src/updates/updaterRollbackAndCancel.test.ts` failed all four tests against the base and passed all four after the carry. The fixture explicitly creates the staged tree with mode 0755 for hosts with umask 0002. The four related updater suites passed 108 tests. `pnpm -r typecheck` completed 19 packages and the desktop package passed again after extraction.
- NOT RUN: Windows runtime and macOS installer execution on this Linux host. The coordinator will run independent C4 review on the replacement PR.

## Original goal
Land all four Wave 2 Batch 1 P0 fixes from the R2-6 deep audit (P0 #1, #3, #4, #5) cleanly within exclusive file scope (`crates/goat2-host-core/src` strictly `+0L`, zero overlap with sibling Wave 2 lanes or `#7849`), backed by RED->GREEN regression tests and an independent C4 Code C-Gate PASS.

## Baseline & Audit Evidence
- Launch base: `fc119ed77b1` (rebased cleanly onto `origin/goat2` `09b7e17717`, Train #6, with zero conflicts).
- Audit source: R2-6 Wave 2 Deep Audit findings #1, #3, #4, #5 (reported on origin board, verified directly by code inspection and RED regression tests):
  1. **P0 #1 (JSON Smuggling):** `crates/goat2-host-mcp/src/oauth/gateway/policy.rs` gated `has_misspelled_call_key` (which also omitted `arguments`) and canonical body re-serialization inside `if !scope.is_all()`; `gateway.rs`, `peer_mcp_proxy.rs`, and `scope.rs` relied on `serde_json::from_slice` (last-key-wins) without recursive duplicate-key rejection or case-variant checks.
  2. **P0 #3 (Windows UNC Pipe & `load_secret`):** `crates/goat2-host-terminal/src/terminal/paths.rs` returned Windows `herdr-core/config.toml` `socket` verbatim without rejecting remote UNC (`\\attacker\pipe\...`) or non-`herdr-core-` pipes; `crates/goat2-host-mcp/src/mcp/operations.rs` hard-stubbed `#[cfg(not(unix))] fn load_secret`, breaking all `operation.*` MCP tools on Windows.
  3. **P0 #4 (Boot-Bricking SQLite Corruption):** `crates/goat2-memory/src/sync_db/state.rs`, `crates/goat2-host-screen/src/screen/journal.rs`, and `crates/goat2-host-ports/src/scheduled_tasks/store.rs` propagated `DatabaseCorrupt | NotADatabase` straight out of `Host::open_with_factories`.
  4. **P0 #5 (Desktop Updater Rollback & `cancelHandOff` Race):** `apps/desktop/src/updates/swapHelperScript.ts` and `windowsHelperScript.ts` destroyed/overwrote the previous app immediately upon swap with no boot-health verification or automatic rollback; `apps/desktop/src/updates/desktopUpdateBackend.ts` released `swap.lock` in `cancelHandOff()` without waiting for the helper PID to exit.

## Decisions
- **Shared strict JSON-RPC parser in `goat2-host-connectors::scope` (re-exported via `goat2-host-ports::connectors::scope`):** Avoided new crate dependencies while sharing `parse_json_no_duplicate_keys`, `has_misspelled_jsonrpc_call_key`, and `validate_jsonrpc_call_keys` across `scope.rs`, `gateway.rs`, `gateway/policy.rs`, and `peer_mcp_proxy.rs`. Duplicate JSON keys are now rejected fail-closed with HTTP 400 (`crates/goat2-host-mcp/src/oauth/tests/hardening.rs` updated from legacy `200` expectation).
- **Windows `load_secret` folder ownership (C-Gate R1 P1-1):** Windows `load_secret` requires `mcp-keys/` to already exist via `Pinned::open_readonly` (matching Unix) so early `operation.read`/`wait` calls can never create an empty `mcp-keys/` without `mcp-keys.sqlite` and trip `KeyStore`'s `mcp-keys.refused` latch.
- **SQLite `fn open` closure preservation:** Kept SQLite open/init logic in closures inside `SyncDb::open` and `ScheduleStore::open` so `scripts/perf-guards-allowlist.json` site keys remain unchanged (`sqlite-wal-missing-pragmas: 12/12`) without touching out-of-scope allowlist files. All three quarantine helpers validate all four suffixes (`""`, `"-wal"`, `"-shm"`, `"-journal"`) read-only for symlinks/non-regular files before renaming any sidecar (C-Gate R1 P2-1).
- **Atomic updater rollback + process teardown (C-Gate R1 P1-2/P1-3/P2-2/P2-3/P3-1/P3-2):**
  - POSIX `SWAP_HELPER_SCRIPT` preserves `<target>.rollback` until `desktop-update-install.json` clears (or `confirmWorkspaceMounted()` cleans it after `installOnQuit`), terminates hung new-app processes (`SIGTERM -> SIGKILL` on `RELAUNCH_PID` + `sweep_stray_singleton_holder "$ROLLBACK_PATH" rollback`), atomically exchanges `<target>.rollback` back via `$SWAP_BIN --internal-swap-exchange` / Perl / Python3 (with post-open `lstat` non-symlink checks), records validated `targetVersion` into `blocked-update-version.json`, and relaunches the previous app.
  - Windows `WINDOWS_INSTALL_HELPER_SCRIPT` backs up `$installDir` to `<installDir>.rollback`, verifies `desktop-update-install.json` clearance, stops owned sidecars + probes file locks inside `Restore-RollbackDir` before moving `$installDir`, cleans `.rollback` on installer-timeout exits, and disposes `Start-App` handles in `Start-Previous`.
  - `desktopUpdateBackend.ts` coalesces concurrent `cancelHandOff()` calls, waits for `helperPid` exit before releasing `swap.lock`, cleans `<target>.rollback` on `confirmWorkspaceMounted()`, and blocks reinstalling rolled-back versions recorded in `blocked-update-version.json`.

## Active Branches/SHAs
| Branch | Owner | Scope | Base -> Tip (2026-12-29) |
|---|---|---|---|
| `goat/b575e408` | Wave 2 Batch 1 P0 Lane | Exclusive P0 #1/#3/#4/#5 scope (`goat2-host-core/src` `+0L`) | Rebased on `origin/goat2` (`09b7e17717`); local commit recorded in PR body & bundle |

## Verification Proofs
- **RED -> GREEN proofs (observed before vs after fix):**
  - P0 #1: `scope_rejects_case_variant_jsonrpc_call_keys_and_401_replay` (RED `Allow` -> GREEN), `policy_rejects_case_variants_and_canonicalizes_even_when_scope_is_all` (RED panic -> GREEN), `gateway_http_rejects_duplicate_and_case_variant_json_when_unscoped` (GREEN), `peer_proxy_envelope_rejects_duplicate_and_case_variant_keys` (GREEN).
  - P0 #3: `windows_config_file_rejects_remote_unc_and_non_herdr_pipes` (RED returned `\\attacker.evil\...` -> GREEN), `load_secret_creates_reloads_and_validates_key_file` (GREEN).
  - P0 #4: `sync_db_open_quarantines_corrupt_db_recreates_and_sets_snapshot_needed`, `cell_journal_open_quarantines_corrupt_db_and_recreates_clean_store`, `schedule_store_open_quarantines_corrupt_db_and_recreates_clean_store` (all 3 RED `NotADatabase` -> GREEN + interior B-tree corruption test GREEN).
  - P0 #5: `apps/desktop/src/updates/updaterRollbackAndCancel.test.ts` (4/4 RED -> 4/4 GREEN).
- **Independent Code C-Gate Review (`gemini-4-neon`, `thought_level=high`, `full-access`):**
  - Round 1: `VERDICT: FAIL` (3 P1, 3 P2, 2 P3) — all 8 findings fixed.
  - Round 2: `VERDICT: PASS` (0 P0, 0 P1, 0 P2, 0 P3).
- **Final HEAD checks (re-run after rebase & commit):**
  - `cargo fmt --check` -> PASS
  - `cargo clippy --all-targets -p goat2-host-connectors -p goat2-host-mcp -p goat2-host-ws -p goat2-host-terminal -p goat2-memory -p goat2-host-screen -p goat2-host-ports -- -D warnings` -> 0 warnings
  - Targeted Rust test suites (`goat2-host-connectors` 169/169, `goat2-host-terminal` 11/11, `goat2-memory sync_db` 4/4, `goat2-host-screen screen::journal` 25/25, `goat2-host-ports scheduled_tasks::store::tests` 8/8, `goat2-host-mcp` `oauth::tests` + `oauth::gateway` + `mcp::operations`, `goat2-host-ws` peer proxy tests) -> PASS
  - `pnpm --filter @goat2/desktop typecheck` -> 0 errors
  - Desktop updater test suites (`updaterRollbackAndCancel.test.ts`, `windowsUpdateInstaller.test.ts`, `desktopUpdateBackend.test.ts`, `applyVerifiedUpdate.test.ts`, `updaterHardening.test.ts`) -> PASS
  - `pnpm check:parity` -> 0 findings
  - `pnpm check:ratchets` -> PASS
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings
- **NOT RUN:**
  - Live Windows host execution of `#[cfg(windows)] load_secret` in `operations.rs` and `WINDOWS_INSTALL_HELPER_SCRIPT` (verified via static audit against `goat2_engine_api::owner_acl` APIs and PowerShell script contract tests on macOS).
  - Full workspace `cargo test --workspace` (targeted crate suites + clippy across all 7 affected crates run instead).

## Open Gaps
None within Wave 2 Batch 1 P0 scope. Ready for coordinator batching and Windows CI validation on the train tip.
