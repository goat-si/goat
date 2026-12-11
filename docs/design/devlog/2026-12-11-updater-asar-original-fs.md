# Updater: hash staged app folders with original-fs (app.asar stays one file)

## Problem
macOS Nightly 20261210.3 -> 20261211.1 failed twice with "pre-swap TOCTOU or signed-tree integrity check failed;
installed app left unchanged". Packaged builds hold `Contents/Resources/app.asar` (macOS) and `resources/app.asar`
(Linux tarball). Electron patches `node:fs` and `node:fs/promises` in the main process: `lstat(".../app.asar")` reports a
folder and `readdir` lists the archive's entries. `computeTreeManifestSha256` in
`apps/desktop/src/updates/prepareInPlaceUpdate.ts` therefore wrote `D\tContents/Resources/app.asar` plus the inner files,
while goat2-host (`crates/goat2-host-kit/src/swap_exchange.rs`), Perl and Python in `swapHelperScript.ts` write one
`F\t...app.asar\t<size>\t<sha256>` line. Every packaged in-place update on macOS and Linux tarballs exited 13 before the swap.
The patched `cp` (cross-device staging fallback) also fails on a valid archive with "Invalid package".

Base: `origin/goat2` @ `3393ca9e2b`.

## Change
- `apps/desktop/src/updates/rawFs.ts`: `createRequire(import.meta.url)("original-fs").promises` inside Electron,
  `node:fs/promises` in plain Node; throws an `UpdateDiagnostic` if original-fs has no promises API (no fallback to
  the patched module). `process.noAsar` is never touched.
- `prepareInPlaceUpdate.ts`, `handoffPreparedUpdate.ts`, `updateLeftovers.ts`, `updateIntegrity.ts` take their fs
  functions from `rawFs` (tree manifest, quick seal, containment, chmod pass, tree size, EXDEV `cp`/`rm`, staging and
  swap-sibling sweeps, prepared-handle check, bundle fingerprint). `treeBytes` and `stageBesideTarget` are exported for the test.
- `swapHelperScript.ts`: the failure log names the verifier exit code: `... integrity check failed (code $ex_rc); ...`.
- Audit of the other files under `apps/desktop/src/updates/`: `desktopUpdateBackend.ts` reads the download cache and
  `<resourcesPath>/release-public-key.pem` (beside app.asar, never inside); `updateCache`, `feedSerial`, `swapBootGuard*`,
  `ElectronUpdaterAdapter`, `FileUpdateStorage`, `updateInstallRecord`, `windowsUpdateInstaller` touch update metadata,
  lock and installer files only; `detectUpdateEnvironment` probes writability of the install folder (mkdtemp/rmdir of an
  empty probe dir). None walks into a bundle, so they keep `node:fs`.

## Evidence
- Real Electron 45.5.0 (Node 24.22.3) on Linux, `ELECTRON_RUN_AS_NODE=1` and as a GUI main with
  `--ozone-platform=headless`: patched `lstat(app.asar).isDirectory() === true`, `readdir(app.asar)` lists entries;
  `original-fs` sees a file and its promises API has cp, rm, open, chmod, statfs, readdir, realpath.
- `apps/desktop/src/updates/updaterAsarFs.test.ts` (4 tests): a real app.asar (packed with
  `scripts/pack-app-asar.ts`) inside a fake bundle; the walkers run in a child with the ASAR hook (plain-Node stand-in
  `src/test-fixtures/electronAsarFsHook.mjs`, and real Electron when its binary is installed) and must match the
  unhooked view; `goat2-host --internal-verify-manifest` (target/debug, when built) accepts the app's manifest and returns
  13 for a wrong one; `SWAP_HELPER_SCRIPT` (Python on Linux, Perl on macOS) swaps with it; a wrong manifest logs
  `(code 13)`.
- RED (walkers forced back onto patched `node:fs/promises`): stand-in and real Electron fail identically: manifest
  `09b82031...` vs `fefd6a1b...`, treeBytes 168 vs 968, `verifyPreparedHandleIntact` false, app.asar left 0664, EXDEV
  staging "Invalid package". Old helper log had no code. GREEN: 4/4 pass.
- Packaged probe: rolldown ESM bundle of `prepareInPlaceUpdate.ts` packed into app.asar and run as Electron's main
  from inside the archive: patched fs sees a folder, the updater's manifest/bytes equal plain Node's.
- Gates on this branch: `apps/desktop` `node --test src/updates/*.test.ts` 274/274 under umask 022 (5 swap-helper
  tests in applyVerifiedUpdate.test.ts fail on the unchanged base too under umask 0002: their fixtures are
  group-writable, which every verifier refuses); `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:parity`,
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings) exit 0.
- Review: Codex gpt-6.1-terra high, code review and web research review in parallel: P0/P1 none. P2 (no EXDEV
  cross-device test) fixed in this branch; P2 (packaged ESM inside app.asar) covered by the probe above. Research
  sources: electron v45.5.0 `lib/node/asar-fs-wrapper.ts`, `script/node/generate_original_fs.py`; past original-fs
  regressions electron/electron#41209 (Electron 29) and #42132 (Electron 31).

NOT RUN: macOS packaged update end to end (signed Nightly to Nightly), Windows (no asar walk on that path), real
Electron test in CI (it skips when the Electron binary is not installed; the stand-in hook test always runs).
