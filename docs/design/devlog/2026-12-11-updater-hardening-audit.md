# Desktop & Host Auto-Updater Hardening Audit (2026-12-11)

## Goal

Eliminate cross-OS P0/P1 defects across the desktop auto-updater verification, boot-guard, state-machine retry/cancel, Windows NSIS recovery, macOS/Linux staging/swap, and force-quit/relaunch paths, with RED→GREEN regression proofs and independent pre-PR review.

## Baseline & Audit Evidence

- **Baseline commit:** `5d695383a0cd119817faab727529f4fd45024c12` on `origin/goat2` (2026-12-11).
- **Already landed at baseline (verified in code, not re-reported):** `apps/desktop/src/updates/rawFs.ts` (`original-fs.promises` for ASAR-safe reads), second-pass pre-swap rehash and Linux group/other write-bit clearing, signed feed serial / `minOs` / AppTranslocation handling, and joined update checks.
- **Proven P0/P1 defects fixed in this slice (inferred from code review + observed RED before fixes on `5d695383a0c`, GREEN after):**
  - **D1 (P0 · Windows Authenticode):** `apps/desktop/src/updates/windowsAuthenticode.ts` passed `currentExe` and `setupPath` as trailing arguments after PowerShell `-Command`, which Windows PowerShell 5.1 joins into the script text rather than binding `$args[0]`/`$args[1]`, and parsed `Subject` with a regex that broke on quoted commas. Fixed by passing both paths exclusively via child environment variables (`GOAT_UPDATE_AUTH_CURRENT`, `GOAT_UPDATE_AUTH_SETUP`), adding explicit `env` plumbing through `InPlaceUpdateDeps.execFile` (`apps/desktop/src/updates/prepareInPlaceUpdate.ts`, `apps/desktop/src/updates/applyVerifiedUpdate.ts`), and extracting the publisher via `X509Certificate2.GetNameInfo(SimpleName, false)`.
  - **D2 (P0 · macOS/Linux boot guard):** `apps/desktop/src/main.ts` used `existsSync()` to detect Chromium's POSIX `SingletonLock`, which is a dangling symlink (`<host>-<pid>`) so `stat` always returns `false`. Switched `swap.lock` and `SingletonLock` trigger checks to an `lstatSync`-based helper.
  - **D3 (P0 · All OS retry & recovery state machine/UI):** `DesktopUpdates.download()` and `install()` previously refused retry from typed retryable error states (`error_disk_space`, `error_permission`, `error_retryable`, `timeout_stalled`), `performInstall()` left stale `stagedVersion`/`preStaged` after install failure, `apps/web/src/desktop/desktopUpdates.ts` left `pendingAction` stuck on install errors and mapped `error_permission` without retry, `DesktopAppRow.tsx` hid Retry on retryable permission/install errors, `RestartCoordinators.tsx` did not dispatch `download` actions, `AboutSettingsPage.tsx` let `ready` override `unlinked_bundle_restart_required` / install retry states, and `UpdateEverythingDialog.tsx` called `installUpdate()` instead of `forceQuitAndRelaunch()` for `unlinked_bundle_restart_required`.
  - **D4 (P0 · All OS cancel race):** `DesktopUpdates.performInstall()` checked `restartCancelled` only before `refreshRunningWorkCount()` and `askInstall()`. Added post-await `restartCancelled` checks (removing any written install record before aborting).
  - **D5 (P0 · All OS escape-hatch & unlinked-bundle relaunch):** `apps/desktop/src/mainSubsystemInstall.ts` skipped `app.relaunch()` on Windows and used `app.relaunch()` + `app.exit(0)` on packaged macOS and Linux AppImage without stopping owned hosts. Extracted `apps/desktop/src/updates/forceQuitRelaunch.ts` with bounded owned-host stop (2 s timeout), awaited child `"spawn"`/`"error"` handling, target launchability preflight, macOS LaunchServices (`open -n` → `open` → direct on-disk bundle executable fallback), Linux AppImage (`$APPIMAGE` → `APPIMAGE_EXTRACT_AND_RUN=1` → executable fallback) with zombie-safe 600 ms startup probing, Windows/unpackaged `app.relaunch()`, and exhausted-fallback user recovery alerts (`open -R` + bounded `osascript` alert on macOS; `notify-send` → `zenity` → `kdialog` exit-code fallthrough on Linux).
  - **D6 (P1 · Windows NSIS timeout recovery):** `apps/desktop/src/updates/windowsHelperScript.ts` now recognizes an untouched `$installDir` (`$mainExePath` present and `$oldDir` absent) on NSIS timeout, clears stale update markers, and relaunches the intact previous install while preserving the certificate-renewal contract (no `SignerCertificate` check in the post-quit helper). `apps/web/src/desktop/desktopUpdates.ts` surfaces `failure.detail` for `installer-timeout` when present.
  - **D7 (P1 · All OS streaming signatures):** `apps/desktop/src/updates/ElectronUpdaterAdapter.ts` exempts `"ed25519-sha512"` streaming verification from the single-buffer `maxEd25519Bytes` ceiling.
  - **D8 (P1 · All OS pre-staged reuse on defer):** `apps/desktop/src/updates/handoffPreparedUpdate.ts` and `apps/desktop/src/updates/desktopUpdateBackend.ts` preserve a valid `PreparedUpdateHandle` when `beforeHandoff()` defers (re-storing unless `prepareGen` advanced; one-shot `applyVerifiedUpdateInPlace` still disposes on defer).
  - **D9 (P1 · macOS staging & LaunchServices):** `apps/desktop/src/updates/prepareInPlaceUpdate.ts` clears group/other write bits on macOS staged `.app` bundles before `verifyMacApp()`, and `apps/desktop/src/updates/swapHelperScript.ts` uses `lsregister -f` without `-R` so nested Electron Helper `.app` bundles are not registered.
  - **D10 (P1 · Linux background relaunch):** `apps/desktop/src/updates/swapHelperScript.ts` passes `BACKGROUND_RELAUNCH_FLAG` in the `exec)` branch when `ACTIVATION=background`.
  - **D11 (P1 · All OS updater hygiene):** `desktopUpdatesHelpers.ts` accepts `payload.transferred ?? payload.bytesTransferred`; `updateInstallRecord.ts` writes atomically via temp+rename; `menuUpdateCheck.ts` displays a warning dialog for `unlinked_bundle_restart_required`; `prepareInPlaceUpdate.ts` probes `Contents` via `lstat` before `assertUpdateWritable`; `updateLeftovers.ts` respects `hasLivePreparedClaim` in `sweepStaleStaging`; `DesktopUpdaterIpc.ts` catches `beforeInstall` rejections so fail-closed handling runs; `detectUpdateEnvironment.ts` probes directory writability once.

## Decisions

- **Preserve Windows certificate-renewal invariant (`#4764`):** Publisher CN validation remains in pre-quit `windowsAuthenticode.ts` using `GetNameInfo(SimpleName, false)`; the post-quit PowerShell helper continues accepting any valid Authenticode signature because Ed25519 already authenticates `setup.exe`.
- **Preserve GOAT 1 install-failure retry contract:** EACCES/EPERM/EROFS failures in `DesktopUpdates.performInstall()` remain on `status: "downloaded"` with `errorContext: "install"`, `canRetry: true`, and cleared `stagedVersion: null` / `preStaged: false`.
- **Justified `OS-NOTIFY` allowlist entry:** Added `apps/desktop/src/updates/forceQuitRelaunch.ts` (`maxMatches: 2`) to `scripts/lib/os-side-effect-allowlist.ts` strictly for the post-exit failure alert when the user explicitly clicked "Quit & reopen" / "Force quit & relaunch" and every launch fallback failed.
- **Retry action reservation & unlinked-bundle preservation (from independent review):** `DesktopUpdates.download()` reserves `this.action = "stage"` before awaiting `downloadedFileExists()`, revalidates `status`/`channel`/`version`/`file` after the await, and preserves `unlinked_bundle_restart_required` across `stageDownloaded()` and `downloadReserved()`.

## Active Branches/SHAs

| Branch | Scope | Tip SHA (date) |
|---|---|---|
| `goat2_updater-defect-hardening` | D1–D11 fixes + regression tests (`apps/desktop`, `apps/web`) | `9f0ddee4d8a` (2026-12-11) |
| `goat2_updater-defect-hardening` | R1 review fixes (awaited helper spawn/error, retry action reservation) | `3d28c0cf18b` (2026-12-11) |
| `goat2_updater-defect-hardening` | R2 review fixes (POSIX fallback chain, zombie-safe probe, unlinked state preservation) | `7349264c319` (2026-12-11) |
| `goat2_updater-defect-hardening` | R3 review fix (exhausted-fallback recovery alerts + allowlist) | `4c088119426` (2026-12-11) |
| `goat2_updater-defect-hardening` | R4 review fix (Linux alert exit-code fallthrough `notify-send` → `zenity` → `kdialog`) | `743ea76cdf8` (2026-12-11) |

## Verification Proofs

- **Independent pre-PR review (Codex `gpt-6.1-terra`, `reasoningEffort: "high"`, `role: "review"`):** Reported `PASS — no remaining P0/P1 findings` on `743ea76cdf8c34ee76e6cad8a796641690c27438`.
- **Verified on branch tip (observed now):**
  - `node --test apps/desktop/src/updates/updaterHardening.test.ts scripts/lib/os-side-effects.test.ts` → 22/22 passed (0 failed) on `743ea76cdf8`.
  - Full final verification gates (`pnpm --filter @goat2/desktop test`, targeted `@goat2/web` updater/settings Vitest suite, `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:parity`, `pnpm check:i18n`, `node scripts/check-discipline.ts origin/goat2 HEAD`) run on the final PR head commit after adding this devlog (exact results recorded in the PR description).
- **NOT RUN:**
  - Real Windows PowerShell 5.1 Authenticode / NSIS installer E2E execution (no Windows host in this lane; verified via script/unit tests).
  - Real packaged macOS `.app` and Linux AppImage GUI relaunch / live desktop notification delivery (verified via real `/bin/sh` helper execution with stubbed binaries).
  - `cargo test --workspace` / Rust clippy (zero Rust files were modified in this PR).
  - UI screenshot capture (updater state/action wiring changes only; no visual layout redesign).

## Open Gaps

1. **P2 — Native Windows Job Object containment** (`apps/desktop/src/hostProcessGroup.ts`, `apps/desktop/src/hostSupervisor.ts`): bind owned Windows `goat2-host.exe` processes to a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object so child trees and ConPTY sessions terminate deterministically during swap.
2. **P2 — Attached host executable path reporting** (`apps/desktop/src/hostSupervisor.ts`, `apps/desktop/src/mainSubsystemInstall.ts`): include attached host PIDs whose executable lives inside `targetPath` / `$INSTDIR` in `hostProcessId`.
3. **P2 — Deduplicate pre-install hashing** (`apps/desktop/src/updates/DesktopUpdates.ts`, `apps/desktop/src/updates/ElectronUpdaterAdapter.ts`): avoid double full-bundle + DMG hashing across `hasBundleSwap()` and `quitAndInstall()` in the same install turn while preserving integrity checks.
4. **P2 — Roll out streaming `"ed25519-sha512"` release signatures & production ML-DSA-65 key** (`scripts/release/verify-release-artifacts.ts`, `crates/goat2-host-service/src/update/pq.rs`): enable after clients have shipped D7.
