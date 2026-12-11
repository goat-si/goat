# Cross-Surface File Handoff: Safe `upload_roots` & Isolated Agent Downloads

## Goal
Unblock end-to-end browser download -> optional edit -> browser upload handoffs across surfaces without weakening filesystem containment or changing interactive user download dialogs:
1. Admit host-provisioned per-thread scratch and isolated agent download roots alongside validated workspace roots in `upload_roots`, while failing closed on symlinks, `..` traversal, overly broad/personal roots, sibling thread buckets, and secret/credential files.
2. Route Electron agent/background tab downloads into `<dataDir>/agent-downloads/<thread-bucket>` with path containment, symlink checks, collision-safe naming, and an auto-save size cap, while preserving Electron's native Save dialog for interactive person-owned tabs and after explicit human takeover.
3. Make `tab.waitFor({ download })` deterministic across multi-step CDP clicks (`mousePressed` -> `mouseReleased`), `evaluate()`-triggered downloads, and popup-initiated downloads (including download-only popups that close immediately).

## Baseline & Audit Evidence
- Baseline commit: `f06fd3072ba` (`goat2`, 2026-12-11).
- Inferred & observed gaps before this change:
  - `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/screen_run.rs:166-179` and `crates/goat2-host-core/src/control/repl.rs:342-357` admitted only `resolve_thread_cwd(&card)` into `upload_roots` (and `Vec::new()` for unbound REPL sessions), omitting thread scratch (`GOAT_SCRATCH`) and isolated agent downloads while failing to reject overly broad workspace roots (`$HOME`, `~/Downloads`, `/tmp`).
  - `crates/goat2-host-screen/src/screen/upload_guard.rs:133-197` enforced `O_NOFOLLOW` below each root but did not reject symlinked roots themselves or secret/credential files (`.env`, `.ssh/id_rsa`, `*.key`/`*.pem`, `host.json`, `.git/config`) inside an admitted root. Observed RED test: `upload_guard::tests::rejects_secret_files_and_symlinked_roots_fail_closed` failed on `.env` before the fix.
  - `apps/desktop/src/mainSubsystemInstall.ts:377-381` wired `createBrowserDownloadManager` without `getAgentDownloadsDir`, causing agent downloads to fall back to `app.getPath("downloads")` (`~/Downloads`), outside `upload_roots`.
  - `apps/desktop/src/preview/Downloads.ts:374-386` did not cancel on `mkdir` failure, did not verify symlink/base-dir containment on auto-save directories, and did not bound auto-save file size.
  - `apps/desktop/src/preview/automation/AutomationPorts.ts:711` overwrote `lastEffectAt` on every CDP sub-step (`mouseReleased`), dropping fast downloads that started during `mousePressed`. Observed RED test: `ScreenTabLeapfrog.test.ts` mid-click download test timed out (`false !== true`) before the fix.
  - `apps/desktop/src/preview/Manager.ts:366-371,776-785` checked only `popup.hidden` for popup auto-save and excluded child/closed popups from `downloadsFor(tabId)`.

## Decisions
- **Deterministic per-thread download bucket**: Both Rust (`upload_guard::agent_downloads_bucket`) and Desktop (`Downloads::resolveAgentDownloadsDir`) derive `<dataDir>/agent-downloads/t-<safe16>-<sha256_12>` from `threadId` (with `unscoped` fallback on Desktop when no thread owner is present, which is never admitted into any thread's `upload_roots`). Cross-language golden vectors are locked in unit tests on both sides.
- **Fail-closed upload guard**: `upload_guard::resolve_for_thread` + `open_verified_file` enforce root syntax, non-symlink root check, canonical containment inside host-owned parents for provisioned roots, broad/personal root rejection (`$HOME`, `/`, raw temp dirs, `~/Downloads`, `~/Desktop`, `~/Documents`, `~/Library`, `~/AppData`, GOAT data dirs outside managed worktrees), and credential/secret path blocking alongside existing `O_NOFOLLOW` descriptor opening and private `0700` staging.
- **Action-start timestamp (`lastEffectStartedAt`)**: `AutomationPorts` stamps `lastEffectStartedAt` once before the first effecting CDP call in a lease (and before `effect()` / `evaluate()`), so trailing `mouseReleased` / `keyUp` sub-steps never push the download wait window past a download started on `mousePressed` / `keyDown`.
- **Popup download retention**: `Manager` records managed popup `webContentsId`s per opener (bounded to 32 per tab, cleared on tab close/destroy) so `downloadsFor(openerTabId)` resolves downloads even when a blank download popup closes immediately.

## Active Branches/SHAs
| Scope | Tip / Status |
|---|---|
| Safe `upload_roots`, isolated agent downloads, deterministic `waitFor({ download })` | Round 1 review fixes applied (based on `f06fd3072ba`, R1 reviewed `8bd2f1be946`) |

## Verification Proofs
- `scripts/disk-preflight.sh` -> ok (610 GB free, kache 2.4.0 ok).
- `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo test -p goat2-host-screen --lib upload_guard` -> 6/6 passed (after RED failure on `.env`).
- `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo test -p goat2-host-screen --lib tab_upload` -> 1/1 passed.
- `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo test -p goat2-host-screen --lib leapfrog` -> 9/9 passed.
- `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo check -p goat2-host-core -p goat2-host-mcp-dispatch -p goat2-host-screen --tests` -> passed.
- `node --experimental-strip-types --test apps/desktop/src/preview/Downloads.test.ts apps/desktop/src/screen/ScreenTabLeapfrog.test.ts apps/desktop/src/preview/Manager.test.ts apps/desktop/src/preview/TabLife.test.ts apps/desktop/src/preview/PopupLifecycle.test.ts` -> 74/74 passed (after RED failure on mid-click download race).
- `pnpm -r typecheck` -> passed across all workspace packages.
- `python3 scripts/check-layers.py --manifests` -> ok, 54 crates, 0 without a layer, 0 layer violations.
- `cargo fmt --all -- --check` -> passed.
- `pnpm check:ratchets` -> passed (`host-core-src-lines`: 119668 / 119680).
- `NOT RUN:` Full workspace `cargo test --workspace`, packaged Electron live E2E app run (covered by Fast CI / host unit & desktop harnesses).

- **Round 1 independent review fixes (`8bd2f1be946`)**:
  - Added Windows verbatim prefix stripping (`strip_verbatim` / `simplify_path`), FS-aware `strip_prefix_fs` (case-insensitive on macOS/Windows), and post-handle sensitive path verification on Windows (`upload_guard.rs`).
  - Added `.goat2-release` to sibling GOAT data directory exclusions and scoped `PRIVATE_HOME_SUBTREES` / `PERSONAL_TOP_LEVEL_DIRS` checks to `UploadRootKind::Workspace` so host-provisioned buckets under Windows `%TEMP%` / `%LOCALAPPDATA%` are admitted.
  - Moved `repl.rs` `resolve_for_thread` after emergency-stop and supervisor admission checks so rejected requests never create download directories.
  - Enforced `maxAutoSaveBytes` in `Downloads.ts` `onDone` (with best-effort file removal on cap breach) and strict child-bucket containment (`canonicalDir !== canonicalBase`).
  - Preserved prior `lastEffectStartedAt` in `AutomationActions.ts` when `evaluate()` completes with `readOnly: true`.

## Open Gaps
- Round 2 review confirmation and PR Fast CI merge gate pending.
