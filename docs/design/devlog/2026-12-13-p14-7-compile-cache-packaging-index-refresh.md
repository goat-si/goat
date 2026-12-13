# P14-7: prepared main-process compile cache in packages, and one index refresh per new worktree

## Goal

1. A Linux or Windows desktop package carries a prepared V8 compile cache for every lazy main-process chunk, so the
   first launch after an install or update does not compile them again. The step runs the packaged, fused app itself
   (never RunAsNode), refuses to fake it on a machine that cannot run the target, and fails packaging rather than
   ship an incomplete cache.
2. A worktree GOAT has just created is not hashed again on every status read: the host's lock-free reads
   (`GIT_OPTIONAL_LOCKS=0`) never write back refreshed stat data, so one refresh after creation is needed, without
   ever hiding a real modification.

## Baseline & Audit Evidence

Baseline `7b0ec1c7307b` (origin/goat2, 2026-12-12). GOAT 1 read at goat origin/dev `916b5ccc1b2`.

- Observed: no packaging path called the warm mode. `GOAT2_WARM_COMPILE_CACHE=1` existed only in
  `apps/desktop/src/main.ts:924-925` and `apps/desktop/src/runtime/compileCache.ts` (Perf-R1 gap 1,
  [devlog](./2026-12-11-perf-r1-desktop-reclaim-compile-cache.md)). The brief's premise that macOS warms today does not hold.
- Read in Node's `src/compile_cache.cc` (v24.x): a default cache keys each entry by CRC32 of the absolute file name and
  its folder carries the uid on POSIX, so a cache warmed on a build machine misses everywhere else. Portable mode
  (Node 24.12+, Electron 45 ships Node 24.22.3) keys by the path relative to the cache's runtime folder. Persist writes
  a temporary file and renames it over the entry, so a link at an entry's name is replaced, never written through.
- Read in V8 `src/api/api.cc`: `CachedDataVersionTag` is the V8 version and flag hash only (no CPU features), so a
  cache made on the build runner matches user machines with the same Electron.
- GOAT 1 does this for its server (`scripts/lib/server-compile-cache.ts`): a prepared portable cache in resources with
  a runtime manifest, seeded into a per-user cache by per-file links at launch. Ported for the main process.
- Observed (this Windows 11 x64 machine, git 2.52): right after `git worktree add` of a 401-file repository every
  `GIT_OPTIONAL_LOCKS=0 git status` hashed all 401 files (a clean-filter counter); after one
  `git update-index -q --refresh --force-write-index`, each read hashed 0. The P4-E2 devlog measured the same effect
  on macOS (516 ms after add, 57 ms after a refresh).
- Read: GOAT 1 `apps/server/src/vcs/worktreeIndexRefresh.ts` refreshes a new worktree's index (called at
  `GitVcsDriverCore.ts:4191`); GOAT 2 listed it as not ported (`crates/goat2-host-worktree/src/worktree/create.rs:11-13`).
- Read: `apps/desktop/dist/main.js` has no static import of a chunk (12 lazy chunks, all `import()`), so every
  `dist/*.js` but `main.js` is compiled after the cache is on.

## Decisions

- Prepared cache, not a CI-warmed per-user cache: `GOAT2_WARM_COMPILE_CACHE=prepare` makes the packaged app enable a
  portable cache at `<resources>/node-compile-cache`, import every lazy chunk, check each chunk's entry exists under
  the name `compileCacheKey` computes (CRC32 of the ESM type byte and the relative path; refuses otherwise), copy
  the entries up, remove Node's runtime folder and write `manifest.json` last (format 1, version key, runtime as
  fields: Electron, Node, platform, arch, V8 tag).
- The per-user cache becomes portable. At launch, before the first lazy chunk, each manifest entry the per-user cache
  lacks is linked (symlink; hard link on Windows) to the shipped file, or copied when no link can be made (A-gate P1:
  another volume). Nothing is seeded under `NODE_COMPILE_CACHE`, for another runtime or build, or without a manifest.
- The packaging hook (`apps/desktop/scripts/prepare-compile-cache.ts`) runs the staged, already fused executable
  (RunAsNode stays off; the run never sets `ELECTRON_RUN_AS_NODE`) with an environment built from scratch (scratch
  data dir, home and temp; no `GOAT2_*` host variables, no `NODE_OPTIONS`), `--disable-gpu`, and on Linux
  `--no-sandbox` plus `--ozone-platform=headless` without a display. Only where host OS and native CPU
  (`os.machine()`) equal the target; otherwise skipped with a printed reason. A failed, timed-out (120 s) or
  incomplete run stops packaging; the check requires one entry per lazy chunk, nothing else in the folder.
- `scripts/release/package-platform-release.ts` runs it after the fuses are flipped and read back, before tar or NSIS
  (the Windows uninstall list includes the files); `--compile-cache prepare` is the CLI default, programmatic callers
  opt in. `verify-release-artifacts.ts` checks a shipped cache (none is allowed). The chunk list comes from the packed
  `app.asar` header on all three OSes (`asarDistChunks`), so a name `pack-app-asar.ts` leaves out is never required.
- macOS 3-stage `Sign -> Prepare -> Re-Sign` (`scripts/build-dev-app.sh`, `scripts/release/package-mac-release.ts`,
  `scripts/release/verify-release-artifacts.ts`, `apps/desktop/scripts/prepare-compile-cache.ts`,
  `apps/desktop/scripts/sign-macos-ad-hoc.ts`, `apps/desktop/src/runtime/compileCache.ts`):
  - Stage 1: Pack `Resources/app.asar` + `ElectronAsarIntegrity`, apply 7/7 Electron fuses (`set-electron-fuses.ts`,
    `RunAsNode=false`, never `ELECTRON_RUN_AS_NODE`), pre-sign inner helpers, Electron Framework, and `.app` bundle so
    macOS AMFI allows execution.
  - Stage 2: Run `apps/desktop/scripts/prepare-compile-cache.ts --platform darwin --arch arm64` (native `os.machine()`
    guard, isolated `HOME`, `CFFIXED_USER_HOME`, `TMPDIR`, `GOAT2_DATA_DIR`, stripped `NODE_OPTIONS`/`ELECTRON_RUN_AS_NODE`/ambient
    `GOAT2_*`, 60 s app cap / 120 s packager timeout), verifying 1:1 8-hex CRC32 entries against `app.asar/dist/*.js`
    and 0 stray files. `nodePreparedFs.copyFile` sets `0644` so shipped cache files are world-readable inside
    `/Applications/*.app`; the manifest is written `0644` and the folder `0755`, whatever the packager's umask.
    Unregisters the staged bundle from LaunchServices (`lsregister -u`) even on failure. The packager refuses a stapled
    bundle (`Contents/CodeResources`) before it removes anything, so a shipped app's sealed cache is never touched.
    The run needs no window server, so it runs in every session (the remote build Mac builds over SSH, a Background
    session); a skipped run (no native arm64) fails Nightly/Stable, while Dev goes on and warms at first launch.
    `enablePreparingCompileCache` now allows `darwin` while still refusing unpackaged apps, already-prepared apps, and
    notarized/stapled bundles (`Contents/CodeResources`).
  - Stage 3: Final re-sign sealing `Contents/Resources/node-compile-cache/` into `_CodeSignature/CodeResources`
    (`sign-macos-ad-hoc.ts` skips individual Mach-O signing on data files in `Contents/Resources/node-compile-cache/`
    while the outer bundle seal covers every byte), then verify `codesign --verify --deep --strict`,
    `scripts/verify-electron-fuses.ts`, `scripts/release/audit-electron-fuses.ts` (7/7), zero `.dSYM`, and zero
    AppleDouble `._*`.
  - Release packaging and verification: `package-mac-release.ts` verifies `checkPreparedCompileCache` (with
    `--require-compile-cache` passed in `.github/workflows/goat2-release.yml`), zero `.dSYM`, and zero AppleDouble
    `._*` before notarizing; `verify-release-artifacts.ts` checks `checkPreparedCompileCache` (against
    `app.asar/dist/*.js`) and zero AppleDouble `._*` on both the mounted DMG `.app` and extracted ZIP `.app`.
- Index refresh: ported as v1 (`crates/goat2-host-worktree/src/worktree/index_refresh.rs`), called in `create.rs`
  after a new checkout (and any carried fork snapshot), while GOAT still holds it. Differences: unique copy names,
  the lock is a hard link only, as v1 (C-Gate review 2), the background pass holds the repository's admin lock so GOAT's own
  `git worktree remove` never meets the copy (found while auditing the Unix-only worktree tests).
- Accuracy (A-gate P1): `update-index --refresh` records new stat data only for entries whose contents it read and
  found equal; racily clean entries are compared by content and a changed one is smudged on write. Afterwards the
  index trusts stat data as any refreshed git index does (the agent's first ordinary `git status` writes the same):
  an equal-size edit that also restores the old mtime is not seen without hashing, exactly as for every entry
  `git worktree add` recorded. Forge's opt-in status index copy (`GOAT2_STATUS_INDEX_COPY`) is unchanged.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/8b1ec375 | P14-7 lane (Opus 5.5) | code, tests, PROVENANCE, devlog | see the PR (2026-12-13) |
| goat/c84077fa | P14-7 macOS lane (Opus 5.5) | macOS 3-stage hook, release checks, tests, devlog | see the PR (2026-12-13) |

## Verification Proofs

- RED first (index refresh): with the refresh and install short-circuited, 6 of 8 new tests failed (7 and 9 files hashed
  after a no-op refresh, a held `index.lock` and a rewritten index overwritten, a GOAT-created worktree hashed on every
  read); GREEN after: 8 passed. `cargo test --locked -p goat2-host-worktree` (Windows): 77 passed, 0 failed.
- First slice (Linux and Windows): `node --test apps/desktop/src/runtime/compileCache.test.ts`: 24 passed (Windows, Node 24.19.0); includes a real Node
  round trip (prepare in a resources layout with spaces and non-ASCII, seed a launch, the entry still is the shipped
  file and Node wrote no entry of its own; without seeding Node writes exactly at the computed key).
- First slice: `node --test apps/desktop/scripts/prepare-compile-cache.test.ts`: 14 passed (layout on all three OSes with spaces and
  non-ASCII, guard, environment, check, fake runs).
- macOS slice (macOS arm64, Node 26.12.1): `compileCache.test.ts` 28 and `prepare-compile-cache.test.ts` 23 passed;
  with the release suites (verify-mac-compile-cache, verify-release-artifacts, package-mac-release,
  package-windows-stage, audit-electron-fuses, desktop-fuses, verify-electron-fuses, signpath-workflows,
  check-workflow-pins) 171 passed, 0 failed. Red before: reverting each fix alone fails its test (shipped entry, manifest
  and folder modes under umask 077; the realpath in `startMainCompileCache` and in `prepareBundledCompileCache`, each
  through a linked folder; the stapled-bundle refusal before `rm`; the `Contents/CodeResources` path), 7 of 7.
- Release tests on Linux (WSL2 Ubuntu 26.04 x64, Node 26.12.1): package-windows-stage, package-mac-release,
  verify-release-artifacts, verify-desktop-pen, plus both suites above: 65 passed, 0 failed. On Windows the same
  release files fail 13 tests on the baseline and on this branch alike (symlink EPERM, exec bits).
- Desktop suite on Linux (`pnpm --filter @goat2/desktop test`, Node 26.12.1, scratch copy of the tree,
  `ELECTRON_SKIP_BINARY_DOWNLOAD=1` as CI's PR Web & Desktop job): this branch 1751 tests, 1742 pass, 4 fail, 5
  skipped; the base `7b0ec1c7307b` 1740 tests, 1731 pass, 4 fail, 5 skipped. The same 4 fail on both
  (cuaSafetyBridge x3, updaterAsarFs needing Electron's system libraries); the 11 new tests pass. On Windows the
  desktop suite stalls in the host supervisor tests on both trees (not compared further).
- End to end, Windows 11 x64: Electron 45.5.0 staged with this branch's `dist` in `app.asar`, release fuses flipped
  and read back, folder name with spaces and Hangul. Prepare: 12 entries in 792 ms. A launch of the fused app
  (`GOAT2_WARM_COMPILE_CACHE=1`, scratch data dir): `prepared: 12 linked, 0 copied, 0 present`;
  `NODE_DEBUG_NATIVE=COMPILE_CACHE` reported 12 accepted, 0 rejected; all 12 entries still the shipped files.
- End to end, Linux x64 (WSL2, no DISPLAY/WAYLAND_DISPLAY, so `--ozone-platform=headless --no-sandbox`): prepare 12
  entries in 386 ms; launch 12 linked, 12 accepted, 0 rejected, 12/12 still the shipped files.
- In both launches Node also compiled 5 modules of `dist/node_modules/@goat2/secret-redaction` into the per-user cache:
  they are not top-level chunks and are not prepared.
- End to end, macOS arm64 (real Electron 45.5.0, staged `.app` with spaces and Hangul in bundle name, 7/7 fuses
  flipped, Stage 1 ad-hoc pre-sign -> Stage 2 `prepare-compile-cache.ts` -> Stage 3 ad-hoc re-sign):
  - Stage 2 produced 14/14 world-readable (`0644`) 8-hex CRC32 cache files + `manifest.json` matching `app.asar/dist/*.js`,
    invalidated Stage 1 outer signature as expected, created 0 entries in real `~/Library/{Caches,Application Support,Saved Application State,HTTPStorages}`,
    and left the staged bundle unregistered in LaunchServices.
  - Stage 3 sealed `Contents/Resources/node-compile-cache/manifest.json` into `_CodeSignature/CodeResources` with 0
    `com.apple.cs.*` xattrs on cache data files; `codesign --verify --deep --strict`, `verify-electron-fuses.ts`, and
    `audit-electron-fuses.ts` (7/7) all passed; 1-byte tamper in `manifest.json` broke `codesign --verify --deep --strict`.
  - Read-only launch (`chmod -R a-w`, `GOAT2_WARM_COMPILE_CACHE=1`, `NODE_DEBUG_NATIVE=COMPILE_CACHE`): `prepared: 14 linked, 0 copied, 0 present`,
    14/14 accepted, 0 rejected, `.ready` written into per-user `~/Library/Caches/<bundleId>/node-compile-cache/<version>`,
    0 bytes written to `.app`, and `codesign --verify --deep --strict` still passed after launch.
  - Stage 2 from an SSH (Background) session on the same Mac (`launchctl managername` = `Background`): 14 entries in
    2 s, Stage 3 re-sign and `codesign --verify --deep --strict` passed, so the hook runs where the remote build Mac
    builds. Observed in both sessions: macOS keeps preferences per account (`cfprefsd`), so StoreKit writes
    `SKPurchaseIntentUpdatesLastChecked` into the build account's `~/Library/Preferences/<bundleId>.plist`;
    neither `CFFIXED_USER_HOME` nor `__CFPREFERENCES_AVOID_DAEMON=1` redirects it (gap 6).
- Gates on the final head are listed in the PR description.

NOT RUN: Developer ID hardened-runtime Stage 1/3 signing and notarization on a release runner (requires release keychain/notary profile).
NOT RUN: Linux arm64 and Windows arm64 prepare runs (their release legs run on native arm64 runners; the guard is unit
tested only).
NOT RUN: the release workflows themselves (tag or dispatch only).
NOT RUN: `index_refresh_tests` on Linux and macOS (no Rust toolchain changes in the macOS compile-cache slice).
NOT RUN: `scripts/release/*.test.ts` in Fast CI (those suites require `node_modules` for `@electron/fuses`; they ran locally with 0 failures, while `apps/desktop/src/runtime/compileCache.test.ts` and `apps/desktop/scripts/prepare-compile-cache.test.ts` both run in Fast CI).
NOT RUN: this slice's tests on Linux and Windows machines (the Fast CI hygiene job runs the two desktop files on Linux).
Base failure, not changed here: `scripts/test-dev-app-signing-preflight.sh` fails the same 6 cases (51 pass) on base
`ab4dc06082` and on this branch. Four expect the old `GOAT2_ELECTRON_RUN_AS_NODE` policy (`e3500f3a4007` changed
`build-dev-app.sh` to "unset or 0" without the harness); two are Nightly key-source and `gh` PATH cases. Updating
those expectations needs the coordinator.

## Open Gaps

1. Closed (2026-12-13): macOS 3-stage `Sign -> Prepare -> Re-Sign` packaging hook wired and proven on macOS arm64.
2. P3: prepare the `dist/node_modules` ESM modules too (5 small modules today), which needs nested module paths in the
   manifest.
3. P3: the boot chunk `dist/main.js` is still not cached (Perf-R1 gap 2).
4. P2 (C-Gate review 1): under an AppImage the cache stays off, as before this slice. GOAT 1 seeds a per-launch
   portable folder there and removes it at exit (`scripts/lib/server-compile-cache.ts` @ 916b5ccc1b2). GOAT 2 ships
   no AppImage today; do the same if one ships.
5. P3 (C-Gate review 2): a synchronous refresh killed at its 5-minute bound, or by a dropped creation, can leave
   `index.lock` in the new worktree; remove it only when it was created after the refresh started.
6. P3: a macOS prepare run leaves one StoreKit timestamp key in the build account's preferences for the app's bundle
   id (the app writes the same key on any launch). Environment isolation cannot redirect `cfprefsd`.
7. P3 (macOS C-Gate review 1): `checkPreparedCompileCache` checks a present cache against `app.asar` only when the
   archive lists lazy chunks; with no `app.asar` or no `dist` it checks the cache by itself. Requiring the archive
   changes an existing test expectation ("accepts no cache or a complete one"), which needs the coordinator. On the
   release path the signature check fails first when the sealed `app.asar` is missing.

## C-Gate

- Review 1, Codex `xai/grok-4.7` xhigh on `30229c1f46`: PASS, no P0/P1. P3 fixed: `finishPreparedCompileCache`
  refuses a runtime folder that is not directly inside `<resources>/node-compile-cache` before it removes it, and
  seeding links or copies only a regular shipped file (tests added). P2 AppImage recorded as gap 4.
- Review 2, Codex `anthropic/claude-opus-5-5` xhigh on `30229c1f46`: PASS, no P0/P1. Fixed:
  - P2-1: the index lock is a hard link only (as v1). A lock written as a new file carried the install time as the
    index mtime, so an equal-size edit in the second the copy was refreshed could stop being compared by content.
  - P3-2: a prepare run refuses an app that already has `node-compile-cache` (an installed app; packaging removes it
    first) and refuses macOS until its hook is wired.
  - P3-3: no seeding when the per-user cache and the app are on different Windows drives (Node keys the absolute
    name there; `portableKeyReaches`).
  - P3-4: the prepare run's result comes at most 3 s after the app exited or was killed, even when a helper still
    holds its output (red on Linux without the exit drain: 60 s, green: 3.06 s; on Windows the helper does not hold
    the pipes, so the test passes either way there).
  - P3-5: the hook fails when the run added, removed or rewrote anything in the app folder outside
    `node-compile-cache`.
  - P3-6: the identity test uses equal length and mtime; red with the identity check removed. It then failed once
    in a full Windows run: NTFS carries the old creation time to a file renamed into the name, so the Windows
    identity is now the volume serial number and file index (`managed_record::windows_file_id`): 30 of 30 runs pass.
  - The v1 call is at `GitVcsDriverCore.ts:4191` @ 916b5ccc1b2 (corrected).
  - Not changed, gap 5: P3-1, a refresh killed by its 5-minute bound or a dropped creation can leave `index.lock`
    (same in v1 and in the existing merge step of create.rs).
- macOS slice, Review 1, Codex `xai/grok-4.7` xhigh on `f4891650e7`: PASS, no P0/P1. Confirmed Stage 3 seals the cache
  and Nightly/Stable fail closed on a skip, timeout, partial cache or unexpected output. Fixed: P2-1, the packager
  removed a stapled app's sealed cache before the app refused (now refused first); P3-2, a failed `chmod` was ignored
  and the manifest and folder followed the umask. Not changed, gap 7: P3-3.
- macOS slice, Review 2, Codex `anthropic/claude-opus-5-5` xhigh on `f4891650e7`: PASS, no P0/P1. Fixed: P3-1, red-before
  tests for the modes and both realpaths; P3-2, Linux and Windows took their chunk list from `dist`, not `app.asar`;
  P3-3, a test of the CLI exit codes and the two lines `build-dev-app.sh` matches; P3-4, these proof lines.
  GOAT 1 parity (both reviews): v1 prepares before signing with `ELECTRON_RUN_AS_NODE=1`
  (`scripts/prepare-server-compile-cache.cjs:54` @ 916b5ccc1b2), which the RunAsNode fuse rules out here, hence the
  sign, prepare, re-sign order; v1 also prepares macOS x64 under Rosetta, and GOAT 2 ships macOS arm64 only.
