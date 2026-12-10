# Slice U1 — Cross-OS Update Restart UX, Background Pre-Staging, Swap Race Prevention & CUA Diagnostics

## Goal
Deliver the complete Slice U1 vertical slice on `origin/goat2`:
- 0ms synchronous restart click feedback (`pendingAction` optimistic lock + `<Spinner />` + `RestartProgressOverlay` across all windows with monotonic `{ epoch, seq }`).
- Background pre-staging (`downloading` → `staging` → `ready`) right after download verification so clicking Restart executes only bounded teardown + O(1) atomic swap (`< 1-2s`).
- 3-part swap-window zombie elimination (`swap.lock` + stale `SingletonLock` boot guard before `requestSingleInstanceLock()`, hardened `SWAP_HELPER_SCRIPT`, and startup `(dev, ino)` / `HostTcc::UnlinkedBundle` honesty).
- Cross-OS parity covering all 29 edge cases (macOS M1–M12, Windows W1–W9, Linux L1–L8) and 9-locale i18n.

## Baseline & Audit Evidence
- Baseline commit: `origin/goat2` @ `f75b908dc5f6` (2026-12-10).
- Observed now: `scripts/disk-preflight.sh` passed (`disk-preflight: ok`, `dev-machine-check: ok`).
- Observed from reading code:
  - `apps/desktop/src/updates/applyVerifiedUpdate.ts:539-559` calls `codesign --verify --deep --strict` twice; `SWAP_HELPER_SCRIPT:174` runs unconditional `sleep 1`; no pre-extract `statfs` check before `hdiutil`/`ditto`/`tar`.
  - `apps/desktop/src/main.ts:809` calls `app.requestSingleInstanceLock()` with no prior `swap.lock` or stale POSIX `SingletonLock` guard.
  - `apps/desktop/src/updates/DesktopUpdates.ts:511-661` stages synchronously after click, re-runs `checkFeed()`, and `desktopUpdateBackend.ts:563-565` arms `quittingForUpdate = true` before staging.
  - `apps/desktop/src/updates/updateLeftovers.ts:306-312` has an unconditional early `return []` for any `staging-*` directory.
  - `apps/desktop/src/updates/detectUpdateEnvironment.ts:96-102` returns `undefined` on Linux without checking Flatpak/Snap/Nix/read-only prefixes.
  - `apps/desktop/src/updates/windowsUpdateInstaller.ts:103,337-361` defaults `InstallerTimeoutSeconds = 3600`, does not kill stalled `setup.exe` or call `Start-Previous` on timeout, and checks Authenticode only after app quit.
  - `crates/goat2-host-cua/src/cua/permissions/status.rs:51-62,126-139` converts `proc_pidpath == ENOENT` into `bundle_id: None`, cached permanently in `OnceCell` (`crates/goat2-host-cua/src/cua/status.rs:202-211`).
  - `apps/web/src/desktop/desktopUpdates.ts:232-253` uses renderer-local `version += 1` and swallows IPC rejections in `installUpdate()`.
  - Ratchet constraints (`scripts/ratchets.json`, `apps/desktop/src/bootBundle.test.ts`): zero TS files > 1000 lines, 0 React Compiler bailouts, `web-v1-inward-imports = 0`, boot chunk <= 200 KB without `desktopUpdateBackend.ts`.

## Decisions
- **A-Gate (Codex `gpt-6.1-terra` `xhigh`, `thr_51fc16c977fe06e8e715ba063a5b29c5`) P1/P2 Resolutions:**
  1. **Complete signed-tree integrity (P1 #1):** Keep full Ed25519 + SHA-256 + SHA-512 artifact verification and single-pass `codesign --verify --deep --strict -R=<req>` (with `U9ATA49N28` Team-ID pin) in `prepareInPlaceUpdate()`. Compute a full recursive tree manifest SHA-256 (all files, symlinks, modes, sizes) over the staged tree, re-verify the full manifest + `assertTreeContained` + `(dev, ino)` in `handoffPreparedUpdate()`, and enforce owner + non-symlink + dirfd-anchored exchange + tree-manifest verification inside `SWAP_HELPER_SCRIPT`.
  2. **Exclusive generation-scoped `swap.lock` + synchronous boot guard (P1 #2):** Use `O_CREAT | O_EXCL` generation-scoped `swap.lock`, update with authenticated ready token (`generation:helperPid:startId`), compare-and-remove by generation, run `swapBootGuard` synchronously before `requestSingleInstanceLock()` (preserving early `open-url`/`open-file` registration) with fail-closed 15s timeout (exit 0 without acquiring lock). Never kill processes by pathname/PID alone; require UID + old-inode/unlinked-exe proof. Never delete live GOAT `SingletonLock`.
  3. **Serialized `PreparedUpdateManager` lifecycle (P1 #3):** Single generation-bound owner invalidates and cleans up `PreparedUpdateHandle` on `setChannel`, newer feed offer, `dispose`, or failed handoff; `sweepSwapSiblings` respects live claims while reclaiming dead/unclaimed stale staging leftovers; refresh final `runningWork` + `isPersonAway` right at commit time; await cancel ack before returning to `ready`.
  4. **Transactional OS teardown & Windows safety (P1 #4 + W1 P2):** Restrict forced termination strictly to owned processes/groups (`supervisor.state.mode === "owned"` + `endRecordedEngineGroups`) and handle-verified `$INSTDIR` owned sidecars; never kill unrelated `OpenConsole.exe` or service-managed attached hosts. On Windows NSIS 240s timeout, kill tree, confirm exit, restore `.update-old` only when intact and `$INSTDIR` absent, and fail closed (do not launch) on indeterminate state. Preserve certificate rollover in pre-quit Authenticode check (valid trusted signature + publisher check, not rigid leaf thumbprint equality).
  5. **Linux bundled `renameat2` fallback (P1 #5):** Add `#[cfg(target_os = "linux")]` early-exit `--internal-swap-exchange <new> <target>` at top of `crates/goat2-host/src/main.rs` using `dirfd` (`O_RDONLY | O_DIRECTORY | O_CLOEXEC`) + `fstatat(..., AT_SYMLINK_NOFOLLOW)` + raw `libc::syscall(libc::SYS_renameat2, ...)` (glibc 2.28 safe on x64/arm64), copied to `0700` `$STAGING` before swap; fail closed when no atomic exchange primitive exists.
  6. **Strict monotonic `{ epoch, seq }` & non-sticky optimistic lock (P1 #6):** Track `activeEpoch` + `retiredEpochs` so delayed replies from retired epochs are dropped; never erase live state with `null`; clear `pendingAction` on status transition, explicit refusal/no-op (`!accepted || !completed`), or IPC rejection.
  7. **CUA routing & positive-cache recheck (P2):** Route `HostTcc::UnlinkedBundle` before generic `host_attributed` denial; re-verify cached positive executable path via `symlink_metadata` so post-boot unlinking is caught immediately.
  8. **Versioned streaming signature (P2):** Keep existing `ed25519` untouched; support optional streaming `"ed25519-sha512"` pre-hash signature verification for future >1 GiB manifests without breaking existing manifests.
- Modular file decomposition to preserve `file-lines-over-1000: 0` and `BOOT_BUDGET_BYTES = 200_000`:
  - `apps/desktop/src/updates/swapBootGuard.ts` (zero heavy imports, loaded before `requestSingleInstanceLock()`).
  - `apps/desktop/src/updates/swapHelperScript.ts` (constant POSIX swap helper + env scrubbing).
  - `apps/desktop/src/updates/prepareInPlaceUpdate.ts` (`PreparedUpdateHandle`, `prepareInPlaceUpdate`, `handoffPreparedUpdate`).
  - `apps/desktop/src/updates/updateStateValidator.ts` (zero-Node preload state validator).
  - `apps/desktop/src/updates/windowsAuthenticode.ts` (pre-quit Authenticode check).
  - `apps/desktop/src/app/linuxDesktopEntry.ts` (L6 desktop entry refresh).
  - `apps/web/src/v1/seam/goat2/updates/RestartCoordinators.tsx` exported through `@v1/surfaces` to obey `web-v1-inward-imports: 0`.
- Wire compatibility: keep `"up-to-date"`, `"downloaded"`, and `"error"` in the schema union alongside `"up_to_date"`, `"staging"`, `"ready"`, `"restarting_*"`, `"relaunching"`, `"error_*"`, `"timeout_stalled"`, and `"unlinked_bundle_restart_required"` (always populating `downloadedVersion` alongside `stagedVersion` on `ready`, and `preStaged: false` for external OS installers).
- Strict non-overlap: do not modify `apps/desktop/src/preload.cts:297,306` (`onAgentTab`/`profileId`) or `scripts/ratchets.json`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/10b53f8d` | Slice U1 | Cross-OS update pre-staging, swap race prevention, CUA unlinked-bundle diagnostics, Restart UX + 9-locale i18n | `f75b908dc5f6` (2026-12-10, base) |

## Verification Proofs
- Pending implementation (Phase P / A-Gate in progress).
- `NOT RUN:` all test, typecheck, clippy, ratchet, i18n, discipline, and screenshot checks (not yet built).

## Open Gaps
- A-Gate pre-build audit by Codex `gpt-6.1-terra` (`xhigh`) in progress.
- Collaborator alignment on wire-compat and Linux/Windows edge nuances in flight.
