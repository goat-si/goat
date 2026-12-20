# Supply-Chain, Desktop Quit/Launcher, and Release Promotion Safety Hardening

## Scope

Base `a83b2e181117288789f6011d8406360c98ea633a` (`origin/goat2`), branch `fix/ade-supply-chain-desktop-release-safety`.

Four tightly scoped P0/P1 fixes (Work Class C4) addressing installer signature verification, macOS System Settings TCC quit handling, desktop `openPath` executable guards, and 2-stage safe release promotion with manifest preflight.

## Decisions

1. **P0 — `pen/install/install.sh` pinned Ed25519 signature verification (`8b3950e9f`, `48ca80495`)**
   - Pinned the exact release Ed25519 SPKI public key from `apps/desktop/resources/release-public-key.pem` inside `pen/install/install.sh` (parity with `scripts/install-goat2-server.sh`, zero runtime key override).
   - Verifies `SHA256SUMS.sig` (canonical 88-char base64 round-trip to 64-byte signature, OpenSSL 3+ with OpenSSL 10+-safe regex or isolated `python3 -I` with `cryptography`) over exact copied manifest bytes before parsing checksums or downloading/extracting the archive, with distinct fail-closed diagnostics for missing signature, malformed encoding, invalid signature, and missing verifier tool.
   - Updated `pen/scripts/build.sh` to sign `SHA256SUMS` -> `SHA256SUMS.sig` using a `0700` private temp directory outside `$public` with unified `EXIT` trap cleanup and pre-`cd` key path canonicalization; updated `pen/scripts/installcheck.sh` and `pen/scripts/installcheck.ps1` with ephemeral test Ed25519 keypairs and OpenSSL 3+ / Python fallbacks.
   - Added `scripts/release/pen-install-trust.test.ts` covering key pin parity, `sh -n`, valid, tampered, forged, malformed, missing, Python fallback, and missing-verifier cases.

2. **P1 — `apps/desktop/src/mainQuit.ts` macOS System Settings TCC quit filter (`4e5014ca5`, `3280f4f8f`)**
   - Added pure classifier `apps/desktop/src/macTccQuitFilter.ts` (lazy-loaded via `apps/desktop/src/mainSubsystems.ts` to preserve the 200 KB desktop boot chunk budget and pure-ASCII requirement).
   - Distinguishes macOS System Settings TCC permission-toggle restarts via `'spid'` AppleEvent (`0x73706964` / `keySenderPIDAttr` resolved against strict macOS System Settings / Privacy extension / `tccd` / `universalaccessd` identities), explicit `before-quit`/`will-quit` TCC reason, or active macOS permission guide while unfocused; fails closed on self, Dock, Finder, unknown, focused, and non-macOS quits.
   - Updated `apps/desktop/src/mainQuit.ts` to skip `confirmQuit` modal and `updater.installOnQuit()` on macOS TCC restarts, preempt a pending modal safely with a generation guard without corrupting quit state, and stop an owned host cleanly on direct `will-quit` TCC events.
   - Added `apps/desktop/src/mainQuit.test.ts`.

3. **P1 — `apps/desktop/src/shell/externalLauncher.ts` `openPath` executable guard (`280e2eb8d`, `48ca80495`)**
   - Hardened `apps/desktop/src/shell/localFileOpenGuard.ts` with platform-aware (`win32`/`posix`) extension normalization (case-insensitive, trailing dots/spaces stripped, Windows Alternate Data Streams blocked) covering `.exe`, `.bat`, `.cmd`, `.com`, `.ps1`, `.vbs`, `.js`, `.jse`, `.mjs`, `.cjs`, `.wsf`, `.hta`, `.scr`, `.pif`, `.msi`, `.msp`, `.lnk`, `.url`, `.app`, `.command`, `.tool`, `.sh`, `.pkg`, `.dmg`, `.desktop`, `.AppImage`, macro-enabled documents, shortcuts, and POSIX `+x` regular files across both original and `realpath` targets.
   - Removed the macOS `.app` bypass in `apps/desktop/src/shell/externalLauncher.ts`, enforced fail-closed rejection on non-`"open"` targets, and re-validated `validateAbsoluteLocalPath(decision.resolvedPath, platform)` (blocking Windows symlink -> UNC escapes) while preserving safe document/folder opens and explicit `reveal: true` / `revealInFinder`.
   - Expanded `apps/desktop/src/shell/localFileOpenGuard.test.ts` and `apps/desktop/src/shell/externalLauncher.test.ts`.

4. **P1 — 2-stage safe release promotion, draft PATCH `tag_name` guard, and fast manifest preflight (`17a7d4b85`, `48ca80495`)**
   - Updated `scripts/release/publish-release.ts` so `createDraft` always uses `make_latest: "false"`, every GitHub release `PATCH` explicitly requires and sends `tag_name` (and rejects `prerelease: true` with `make_latest: "true"`), Stage 1 publishes with `make_latest: "false"` and verifies the public tag, published asset digests, and synced `main` feed blob SHAs before Stage 2 promotes stable non-prerelease releases to `make_latest: "true"` (including Stage 2 recovery on non-superseded `already-published` retries).
   - Updated live release PATCH adapters in `scripts/release/promotion-ladder.ts` and `scripts/release/rollback-stable.ts` to pass `tag` and `makeLatest`.
   - Added fast (<5s) offline `scripts/release/release-manifest-preflight.ts` (including `--channel stable --stage rc` handling) wired into `.github/workflows/goat2-release.yml` before `publish-release.ts`, plus `scripts/release/release-manifest-preflight.test.ts` and expanded `scripts/release/publish-release.test.ts`.

## Review Gates

- **Phase A (independent Gemini Neon High):** `REVISE` — surfaced `build.sh`/`installcheck.sh` signing parity, stock Electron 45 macOS runtime signal fallback, `existingPublished` Stage 2 retry recovery, mid-modal preemption, and boot-chunk/ASCII/Seam D constraints; all incorporated before Phase B.
- **Phase C Round 1 (independent Gemini Neon High):** `REQUEST_CHANGES` — surfaced private key temp-dir isolation in `pen/scripts/build.sh`, `--stage rc` desktop feed channel handling in `release-manifest-preflight.ts`, and `installcheck.ps1`/macOS LibreSSL `installcheck.sh` portability.
- **Phase C Round 2 (same Gemini Neon High auditor via `continueFrom`):** `APPROVE` on `48ca80495`.

## Local Verification

Observed on exact implementation head `48ca80495aa9f3859054b14b44d122d198c7a66d`:

- `sh -n pen/install/install.sh pen/scripts/build.sh pen/scripts/installcheck.sh` — exit 0.
- `node --test scripts/release/pen-install-trust.test.ts scripts/release/publish-release.test.ts scripts/release/release-manifest-preflight.test.ts apps/desktop/src/mainQuit.test.ts apps/desktop/src/quitPrompt.test.ts apps/desktop/src/mainPostPaint.test.ts apps/desktop/src/bootBundle.test.ts apps/desktop/src/shell/localFileOpenGuard.test.ts apps/desktop/src/shell/externalLauncher.test.ts` — 69/69 passed (873ms).
- `./apps/desktop/node_modules/.bin/tsc -p apps/desktop/tsconfig.json --noEmit` — exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD` — `discipline: 0 finding(s)`.
- `git diff --check origin/goat2..HEAD` — exit 0.
- `node scripts/check-ratchets.ts` — exit 0 (0 regressions, 0 ceiling raises; `file-lines-over-1000: 0/0`, `windows-visible-child: 0/0`, `recessed-precision-web-invariants: 0/0`, `unwired-seams` passed).

### NOT RUN

- `scripts/release/promotion-ladder.test.ts` and `scripts/release/rollback-stable.test.ts` — require Node 24+/26 for `ml-dsa-65` keygen (this host runs Node v22.24.0).
- `pen/scripts/installcheck.sh` and `pen/scripts/installcheck.ps1` — require full Go multi-target cross-build / Windows PowerShell (`pwsh`) environment; static syntax (`sh -n`) and `pen-install-trust.test.ts` were run locally.
- `cargo fmt --check` and `cargo clippy` — no Rust crates were modified in this branch.
- Full-workspace test sweeps — deferred to remote PR CI per focused-local-tests directive.
