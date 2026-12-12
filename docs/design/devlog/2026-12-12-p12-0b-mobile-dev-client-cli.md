# P12-0b: fast mobile dev-client CLI

## Goal

PRD Part 12 section 6: a mobile `.tsx` edit reaches the Simulator or emulator through Metro Fast Refresh in under a
second instead of a five-minute Release Hermes rebuild. `scripts/mobile-dev-client.ts` keeps one Debug dev client
per native fingerprint, reports in one JSON line what still stands between the machine and Fast Refresh (`--check`),
takes only the missing steps (`--ensure`, `--dry-run`), and stops the Metro it started (`--stop`).

## Baseline & Audit Evidence

Baseline `origin/goat2` `eb5dc02e0db2` (2026-12-12). Observed on this checkout before the design was fixed:

- `@expo/fingerprint` 0.21.5 (resolved through `expo`, with `apps/mobile/fingerprint.config.js`) hashes 114
  sources for iOS in about 3 s: every autolinked native module directory at its resolved pnpm path (the path carries
  version and patch hash), config plugins and plugin packages, the evaluated app config (so env-driven values), package
  scripts, the app icon, and the whole directory of every local module under `apps/mobile/modules`.
- Reversible probes (each edit reverted): two runs gave the same hash; appending to a Swift file in
  `modules/goat-pen/ios` moved the iOS hash; adding the gitignored `modules/goat-pen/ios/Vendor/GoatPen.channel` moved it
  (the bound framework bytes are inputs); appending to an `apps/mobile/src` `.tsx` file did not; a Kotlin edit under
  `modules/*/android` moved only the Android hash.
- `pen/**` is not an Expo source. The Pen bind (`apps/mobile/modules/goat-pen/scripts/build-pen-mobile.sh`) compiles
  `pen` through `replace ../pen` and embeds non-Go files (`go:embed`), and defaults to the release channel.
- A running `expo start --dev-client` serves a dev manifest whose `extra.expoClient._internal.projectRoot` is the
  `apps/mobile` folder of the checkout that started it.
- `scripts/android-build.sh` runs only on lidge, writes APKs to `~/.cache/goat2/android-out/<sha>/` with no record of
  their native inputs, and passes `PEN_CHANNEL` through to the Pen bind.

Audit A (Codex `gpt-6.1-terra`, xhigh), two rounds, both NO-GO; the second round's P1s were answered in the build
(Decisions). GOAT 1 also keyed its native client on Expo's fingerprint (reported by the audit).

## Decisions

- **Fingerprint** = sha256 of {schema, platform, variant `development`, Expo's hash, Pen source hash (Android only),
  `xcodebuild -version` (iOS only)}. Expo's hash is computed in a child process with exactly the build environment
  (host identity scrubbed, `APP_VARIANT=development`, `EXPO_NO_GIT_STATUS=1`). Android ignores the generated Pen AAR
  and hashes the Pen sources instead, so lidge and a Mac compute the same key.
- **Pen (iOS)**: the bound `GoatPen.xcframework` counts only with this tool's marker
  (`Vendor/GoatPen.source.json`: Pen source hash, `dev` channel, a tree hash of the framework bytes). Missing, release
  channel, no marker, changed bytes or stale sources mean `bind-pen`: `PEN_CHANNEL=dev build-pen-mobile.sh ios`, then the
  fingerprint is taken again.
- **Prebuild**: the worktree's own generated `ios/` carries `.goat-dev-client.json` (variant and fingerprint). Any
  mismatch runs `expo prebuild --clean`. Audit round 2 rejected a cheaper prebuild key; correctness won over
  incremental Swift rebuilds.
- **Provenance**: only this tool writes cache entries (`~/.cache/goat2/mobile-dev-client/<platform>-<fp16>/`, written to a
  temporary folder and renamed, newest three per platform kept): iOS from its own `xcodebuild` (Debug, simulator,
  ad hoc `SIMULATOR_SIGNING_SETTINGS` from `scripts/mobile-testflight.ts`), Android only on lidge from
  `scripts/android-build.sh` with `PEN_CHANNEL=dev`. The fingerprint is taken again after a build and the entry
  dropped if it moved. There is no APK import from a path (audit round 2: metadata next to an APK proves nothing).
  A Mac gets an Android entry with `--build-host <ssh-host>:<worktree>`. The tool runs itself on the build host over ssh
  (`--ensure`, which preflights and builds only on a miss) and accepts the report only if that host computed this
  machine's fingerprint. It then copies that host's entry and stores it only if the meta names this fingerprint and
  variant and the APK bytes match the meta's checksum. What a device
  holds is read back from it on every run (the tree hash of the installed app bundle; `sha256sum` of the installed
  `base.apk`), never taken from a local map.
- **Metro**: ours only when `/status` runs and the manifest names this checkout; another checkout or process on the
  port is `port-busy`. A started Metro gets its own session and process group; state records pid, start time and
  port, one record per port per worktree. `--stop` signals each group only while that pid is still that `node`
  process, and refuses when the pid is alive but its start time cannot be read.
- **Devices and UI**: the tool boots the shared device when none is booted and never shuts one down, never sends UI
  input or opens a URL. Device runs pair to an isolated GOAT Dev host through `scripts/mobile-paired-e2e.ts`, printed
  as `pairedHarness` with `--route` and `--keep-device`. It is not spawned, so that harness's own URL opening and
  `adb reverse` teardown stay its own (audit round 2). `adb reverse` is added only when the device port is free. If
  that port already forwards to another host port, the tool reports `port-busy` instead of overwriting it. `--stop`
  removes a reverse only when this tool added it. The add uses `adb reverse --no-rebind`, so a mapping another adb
  client creates after the list is refused, not replaced. Mutating modes take one lock per machine. A stale lock is
  taken over only under a short takeover mutex, after the owner is read again, and only from an owner that is provably
  gone. A takeover mutex left by a run that died is never removed automatically; the error names it for a person.
- **Disk**: every build (Pen bind, prebuild, `xcodebuild`, `android-build.sh` with its `pnpm install`) runs after
  `scripts/disk-preflight.sh` passes (AGENTS.md section 4).
- **Size**: the pure parts live in `scripts/lib/mobile-dev-client.ts` so each file stays under the 1000-line ratchet;
  the entry script re-exports them.
- Tier 1 output is for iterating. PR evidence stays the Tier 4 Release Hermes build
  (`.agents/skills/test-goat-mobile/SKILL.md`).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p12-0b-mobile-dev-client-cli` | P12-0b lane | CLI, tests, skill pointer, CI step, `mobile:dev-client` script | see the PR (2026-12-12) |

## Verification Proofs

- `node --test scripts/mobile-dev-client.test.ts`: RED with the implementation moved aside (`ERR_MODULE_NOT_FOUND`),
  GREEN with it: 25 tests, 0 failures, 0 skipped. The last test runs the real Expo fingerprint on `apps/mobile`. It
  is stable, iOS and Android differ, `modules/goat-pen`, plugins, resolved native dependencies and the evaluated
  config are hashed, and no tracked `apps/mobile/src/**/*.tsx` file is inside a hashed source. In the Node-only CI step
  (no `node_modules`) that test reports skipped with its reason.
- Live, on a Mac without Xcode or adb: `--check` for both platforms prints the documented JSON with
  `next: tool-missing`; `--ensure --dry-run` plans nothing past it; a bad `--route` exits 1.
- Live Metro lifecycle: the exported `startMetro` came up in 4.4 s and outlived its parent. A separate `--check`
  reported it as `ours` with the recorded pid. `--stop` signaled it, the port closed, and no process was left in its
  group. After the per-port state change, two Metros on two ports were both `ours`; one `--stop` stopped both, left
  no group member, and emptied the state. The first run found a real bug, a missing cache folder on a fresh machine,
  now fixed.
- Post-build C gate (Codex `gpt-6.1-terra`, xhigh) round 1 on `04fcc5301e`: REQUEST_CHANGES with four P1s: no Android
  path to a Mac device, a stale-lock takeover race, `adb reverse` overwrite, and no disk preflight. The P2 was one
  Metro record per worktree. All are fixed above and covered by tests.
- C gate round 2 on `7477db11ba`: REQUEST_CHANGES with two P1s. Recovering a stale takeover mutex could race, and
  `adb reverse` had a check-then-write race with other adb clients. Both are fixed in the next commit and covered by
  tests (25 pass). AGENTS.md allows two review rounds, so this fix-forward was not reviewed again.

NOT RUN: Pen bind, `expo prebuild`, `xcodebuild`, `simctl` boot and install, and Fast Refresh on a device, on a
machine with Xcode. NOT RUN: the Android build on lidge, the `--build-host` ssh/scp fetch (lidge was offline from this machine), and
emulator install, reverse, and Metro. Neither tool chain is
on the machine that built this.

## Open Gaps

1. A first live `--ensure` on a Mac with Xcode: confirm the installed bundle's tree hash equals the cached one. If
   `simctl install` rewrites the bundle, every run reinstalls: still correct, but slower.
2. Confirm on lidge that the Android fingerprint matches the one a Mac computes for the same commit.
3. Run `--build-host` once against lidge to confirm the ssh run and scp fetch end to end.
4. P2: the printed paired harness removes its `adb reverse` for 8081 on teardown, including one this tool added, so
   Android iteration after a harness run needs another `--ensure`.
