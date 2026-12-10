# Slice U1 — Cross-OS Update Restart UX, Background Pre-Staging, Swap Race Prevention & CUA Diagnostics

## Goal
Deliver the complete Slice U1 vertical slice on `origin/goat2`:
- 0ms synchronous restart click feedback (`pendingAction` optimistic lock + `<Spinner />` + `RestartProgressOverlay` across all windows with monotonic `{ epoch, seq }`).
- Background pre-staging (`downloading` → `staging` → `ready`) right after download verification so clicking Restart executes only bounded teardown + O(1) atomic swap (`< 1-2s`).
- 3-part swap-window zombie elimination (`swap.lock` + stale `SingletonLock` boot guard before `requestSingleInstanceLock()`, hardened `SWAP_HELPER_SCRIPT`, and eager boot-time `(dev, ino)` + `HostTcc::UnlinkedBundle` honesty).
- Cross-OS parity covering all 29 edge cases (macOS M1–M12, Windows W1–W9, Linux L1–L8) and 9-locale i18n.

## Baseline & Audit Evidence
- Baseline commit: `origin/goat2` @ `f75b908dc5f6` (2026-12-10).
- Disk preflight: `scripts/disk-preflight.sh` passed (`disk-preflight: ok`, `dev-machine-check: ok`).
- Key baseline gaps addressed:
  - `apps/desktop/src/updates/applyVerifiedUpdate.ts` called `codesign --verify --deep --strict` twice; `SWAP_HELPER_SCRIPT` ran unconditional `sleep 1`; no pre-extract `statfs` check before `hdiutil`/`ditto`/`tar`.
  - `apps/desktop/src/main.ts` called `app.requestSingleInstanceLock()` with no prior `swap.lock` or stale POSIX `SingletonLock` guard.
  - `apps/desktop/src/updates/DesktopUpdates.ts` staged synchronously after click, re-ran `checkFeed()`, and armed `quittingForUpdate = true` before staging.
  - `apps/desktop/src/updates/updateLeftovers.ts` returned early for any `staging-*` directory even when dead/unclaimed.
  - `apps/desktop/src/updates/detectUpdateEnvironment.ts` did not detect Linux Flatpak/Snap/Nix/read-only prefixes pre-download.
  - `apps/desktop/src/updates/windowsUpdateInstaller.ts` defaulted `InstallerTimeoutSeconds = 3600`, lacked stalled installer tree teardown/backup proof, and checked Authenticode only after app quit.
  - `crates/goat2-host-cua/src/cua/permissions/status.rs` collapsed `proc_pidpath == ENOENT` into `bundle_id: None` and cached it permanently in `OnceCell`.
  - `apps/web/src/desktop/desktopUpdates.ts` used renderer-local `version += 1` and swallowed IPC rejections in `installUpdate()`.

## Decisions & Audit Resolutions
- **A-Gate Pre-Build Audit (Codex `gpt-6.1-terra` `xhigh`):**
  1. Complete signed-tree integrity: retain full Ed25519 + SHA-256 + SHA-512 verification and single-pass `codesign --verify --deep --strict -R=<req>` (with `U9ATA49N28` Team-ID pin) in `prepareInPlaceUpdate()`, plus recursive tree manifest SHA-256 re-verified before handoff and inside the swap helper.
  2. Exclusive generation-scoped `swap.lock` + synchronous boot guard before `requestSingleInstanceLock()` (preserving early `open-url`/`open-file` listeners) with fail-closed 15s timeout and verified old-inode stray-PID cleanup.
  3. Single generation-serialized `PreparedUpdateManager` lifecycle in `desktopUpdateBackend.ts` (`prepareChain` + synchronous `prepareGen += 1`) with durable `prepared-claim.json` respect in `sweepSwapSiblings`.
  4. Transactional OS teardown: owned-only engine group/sidecar termination, Windows `FileShare.None` pre-NSIS probe, 240s installer timeout with strict teardown & backup verification, and rollover-safe pre-quit Authenticode check.
  5. Cross-OS bundled Rust swap helper in `crates/goat2-host-kit/src/swap_exchange.rs` (`--internal-verify-and-exchange` / `--internal-verify-manifest` / `--internal-swap-exchange`) dispatched before Tokio/logging in `crates/goat2-host/src/main.rs` (0 net increase to `goat2-host-src-lines`).
  6. Monotonic `{ epoch, seq }` multi-window convergence with `retiredEpochs` rejection and non-sticky `pendingAction` lock clearing on transition, refusal/no-op, or rejection.
  7. `HostTcc::UnlinkedBundle` (`computer_use_bundle_unlinked`) routed before generic `host_attributed` denial with non-sticky `HostTccCache`.
  8. Optional versioned streaming `"ed25519-sha512"` pre-hash signature verification without breaking existing `"ed25519"` manifests.
- **C-Gate Review Round 1 (Codex `gpt-6.1-terra` `xhigh`, `NOT READY` on `29066f22eb9`) — 7 P1s fixed in `f4ebbef2e4e`:**
  - Combined dirfd-anchored verification + exchange in the same process (`swap_exchange.rs` + `swapHelperScript.ts`) with fail-closed missing-verifier behavior and raw `SYS_renameat2` (glibc 2.28 safe).
  - Atomic `swap.lock` temp+`datasync` writes, grace window for unreadable locks, 1020s+ TTL matching 900s helper wait, and fail-closed `main.ts` boot guard import handling.
  - Verified old-inode stray `SingletonLock` holder sweep (`lsof -d txt` on macOS, `/proc/$pid/exe` `(deleted)` / `OLD_TARGET_DEVINO` on Linux).
  - Transactional Windows timeout recovery proof; `HostTccCache` `(dev, ino)` swap detection; serialized `prepareChain` in `desktopUpdateBackend.ts`.
- **C-Gate Review Round 2 (Codex `gpt-6.1-terra` `xhigh`, `NOT READY` on `f4ebbef2e4e`) — 6 P1s fixed in `41f6a35d535` + discipline cleanup:**
  1. Extended `crates/goat2-host-kit/src/swap_exchange.rs` to **both macOS and Linux** using `openat(O_NOFOLLOW)` + `fstat(fd)` + full-tree second-pass metadata re-verification immediately before `libc::renameatx_np` / `SYS_renameat2`; copied bundled `goat2-host` into `$STAGING` on macOS as well, and upgraded Perl/Python fallbacks to fd-based `fstat` + second-pass re-verification.
  2. Linearized all `swap.lock` read-check-mutate/unlink operations across `swapBootGuard.ts`, `swapBootGuardBoot.ts`, and `SWAP_HELPER_SCRIPT` under a kernel-atomic POSIX `mkdir` mutex (`swap.lock.mu`).
  3. Read the authenticated `/bin/sh` helper PID from `$STAGING/helper.ready` in `handoffPreparedUpdate.ts` (mandatory in production and under `systemd-run`, never storing transient `systemd-run` client PIDs; fails closed on timeout).
  4. Aligned Windows timeout backup verification to NSIS's real `.goat2-update-folder` marker (`goat2-update-folder/1` or empty) and removed the marker after restore.
  5. Captured `BOOT_RESPONSIBLE_EXE` eagerly at host startup in `crates/goat2-host-core/src/core/host_open.rs` (`HostTcc::capture_boot_identity()`) so even the first CUA probe after an atomic same-path bundle swap detects inode drift.
  6. Enforced `$killExit -in (0, 128)`, `Win32_Process` descendant/install-tree zero-process verification, and `Wait-FileShareProbe $oldExePath` before restoring `.update-old` on Windows installer timeout.
- **Strict Non-Overlap Preserved:** `scripts/ratchets.json` untouched; `apps/desktop/src/preload.cts` `onAgentTab`/`profileId` lines untouched vs base `f75b908dc5f6`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/10b53f8d` | Slice U1 | Cross-OS update pre-staging, swap race prevention, CUA unlinked-bundle diagnostics, Restart UX + 9-locale i18n | `41f6a35d535` + final discipline/devlog commit (2026-12-10) |

## Verification Proofs
Verified fresh on the final head SHA (macOS arm64 dev host):
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-cua -p goat2-host-kit`: **760 passed (7 ignored), 0 failed** (`goat2-host-cua`) + **188 passed, 0 failed** (`goat2-host-kit`, including live macOS `verify_and_exchange` + `reverify_snapshot` tests).
- `cargo clippy -p goat2-host-cua -p goat2-host-kit --tests -- -D warnings`: **0 warnings**.
- `cargo check --workspace --all-targets --locked`: **PASS**.
- `pnpm -r typecheck`: **PASS** (all workspace packages).
- `pnpm check:ratchets`: **PASS** (`file-lines-over-1000: 0/0`, `react-compiler-bailouts: 0/0`, `goat2-host-src-lines: 14355/14355`, `windows-visible-child: 0/0`, `os-side-effect-apis: 0/0`, `web-v1-inward-imports: 0/0`).
- `pnpm check:i18n`: **PASS** (9 languages, 8,710 keys, 0 missing, 0 problems).
- `python3 scripts/v1-lift.py --check`: **PASS** (`1571 lifted, 228 bridges, 68 externals, 0 problems`).
- `node scripts/check-discipline.ts $(git merge-base origin/goat2 HEAD) HEAD`: **PASS** (`0 finding(s)`).
- `node --test apps/desktop/src/bootBundle.test.ts apps/desktop/src/desktopI18n.test.ts apps/desktop/src/preload.updates.test.ts apps/desktop/src/updates/*.test.ts`: **269 passed, 0 failed** (5 Linux-only tar/rename tests skipped on macOS).
- `pnpm --filter @goat2/web exec vitest run src/desktop/ src/v1/seam/goat2/updates/ src/settings/AboutSettingsPage.test.tsx`: **25/25 test files, 177/177 tests PASS**.
- Playwright Light & Dark UI screenshot harness (`apps/web/e2e/update-restart-ux.spec.ts`): **2/2 PASS**; Dark & Light PNGs uploaded to the PR.
- `NOT RUN:` Native Windows NSIS host E2E (PowerShell helper, Authenticode, `Win32_Process` timeout teardown) — verified via static script assertions and mocked unit tests on macOS; full Windows runtime verification relies on cross-platform CI/Windows host.
- `NOT RUN:` Native Linux glibc 2.28 / AppImage FUSE / Flatpak / Snap / Nix / `systemd-run` host E2E — verified via unit tests and `swap_exchange.rs` unit tests on macOS; Linux runtime verification relies on Linux CI/host.
- Note on full `pnpm --filter @goat2/desktop test`: earlier run scored 1,389 passed, 1 pre-existing unrelated failure (`apps/desktop/src/shell/DesktopShellEnvironment.test.ts:201` interactive `/bin/zsh -ilc` timeout due to local shell startup config).

## Open Gaps
- PR opened against `goat2` (not merged per lane instructions). Cross-platform Windows/Linux runtime tests remain to be observed in full CI.
