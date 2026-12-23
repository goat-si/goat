---
name: test-goat-mobile
description: "Verify GOAT 2 Mobile on the iOS Simulator or Android emulator against an isolated, seeded GOAT Dev host: boot it with scripts/mobile-paired-e2e.ts, pair the shared GOAT Dev iPhone or goat-dev emulator over a real Pen link, open the screen under test, drive it with GOAT Phone Use and capture PR evidence. Use for every apps/mobile change that needs simulator or emulator proof, and whenever a mobile screenshot must show real data. Not for TestFlight uploads (docs/operations/mobile-testflight-goat2.md)."
metadata:
  short-description: "Paired mobile E2E: isolated GOAT Dev host, seeded data, real pairing, target screen evidence."
---

# Test GOAT Mobile against an isolated GOAT Dev host

Every Simulator and emulator check pairs the phone to its own scratch **GOAT Dev** host started by
`scripts/mobile-paired-e2e.ts`. The host lives in `~/.cache/goat2/scratch/mobile-paired-e2e/<run>/.goat2-dev`
(the Dev Pen channel the Dev app pairs with), so a run never reads or writes a live data home (`~/.goat2`,
`~/.goat2-dev`, `~/.t3`, any `userdata`) and never pairs the phone to the machine's real GOAT. The script refuses
any other data dir.

## Evidence rule

A landing, splash, sign-in or empty first screen is **not** PR evidence for a mobile UI change. Every mobile UI PR
pairs the phone to an isolated GOAT Dev host with seeded data (or a live turn) and captures the **screen the PR
changed**, populated: the thread, the GOAT Bot chat, the Settings page or the sheet itself. A screenshot that does not
show the changed UI does not count, whatever else is on it. The splash-to-live-UI check in `AGENTS.md` section 8 still
applies; this rule adds what the screenshot must show.

- **Untouched resting `y = 0` & fallback checks (`MNB-10`):** Whenever verifying a screen with a native header, capture
  the initial **untouched resting `y = 0`** frame (do **not** manually pull down or scroll before shooting) so
  ownerless or double-reserved top insets (`F1`/`F2`, `IMG_3434`) cannot be masked. When a PR touches layout chrome,
  tabs, rails, or insets, also verify the applicable non-glass (pre-iOS 26), narrow-width (`<318pt`), or Android
  foldable/cutout fallback paths per [mobile-native-boundary.md](../goat2/references/mobile-native-boundary.md).

## Iterate fast, then capture evidence once

Climb only as far as the change needs. Tiers 1 to 3 are for iterating; only tier 4 produces PR evidence. The general
recipes and the rebuild circuit breaker are in the built-in phone-use skill (`references/phone.md` section 5).

### Quick reference: Fast mobile UI iteration loop (2026-12-19)

Never run slow `clean`, full Release, IPA, or signed APK rebuilds on every UI tweak (`AGENTS.md` section 8):

- **Native iOS (`apps/mobile-ios`, SwiftUI):** Incremental Debug `xcodebuild` with a persistent
  `-derivedDataPath ~/.cache/goat2/derived/<lane>` + keep `GOAT Dev iPhone` open while iterating + verify live UI and
  Korean IME via `$phone-use` (`device.open` + `screen.phone()`), or run headless SwiftUI snapshot PNG tests
  (`UIHostingController`/`ImageRenderer`) for 2–5 s visual inspection:

  ```sh
  # Incremental Debug build (reuse -derivedDataPath; never clean between UI tweaks)
  xcodebuild -scheme <Scheme> -configuration Debug \
    -destination 'platform=iOS Simulator,name=GOAT Dev iPhone' \
    -derivedDataPath ~/.cache/goat2/derived/<lane> build

  # Fast headless SwiftUI snapshot PNGs (2–5 s)
  swift test --filter <SnapshotTest>
  xcodebuild test-without-building -scheme <Scheme> \
    -destination 'platform=iOS Simulator,name=GOAT Dev iPhone' \
    -derivedDataPath ~/.cache/goat2/derived/<lane> -only-testing:<SnapshotTarget>
  ```

- **Native Android (`apps/mobile-android`, Jetpack Compose):** Headless JVM Compose screenshot / Robolectric rendering
  (5–10 s on Linux/CI without emulator or signing) and incremental Debug install + `$phone-use` (`screen.phone()`) for
  live checks:

  ```sh
  # Fast headless JVM Compose / Robolectric render & screenshot checks (5–10 s)
  ./gradlew testDebugUnitTest --build-cache

  # Incremental Debug install for live $phone-use checks
  ./gradlew installDebug --build-cache
  ```

- **React Native (`apps/mobile`):** Reuse one cached Debug dev-client per native fingerprint + Metro Fast Refresh +
  `$phone-use`:

  ```sh
  pnpm mobile:dev-client --platform ios --ensure
  cd apps/mobile && APP_VARIANT=development npx expo start --dev-client
  ```

- **Final Release builds:** Reserve clean, Release Hermes, Xcode archive/IPA, and signed Gradle builds for the final
  pre-release QA/TestFlight/Beta pass (plus the tier 4 evidence build once per pushed head) and native-layer changes —
  never inner-loop UI edits.
- **Rebuild circuit breaker:** Max one build per unchanged native layer; diagnose logs before retrying.

### Detailed tiers (`apps/mobile`)

1. **Tier 1, `.tsx` and other JS changes (most PRs).** Build the Dev app once and keep it. `pnpm --filter
   @goat/mobile ios:dev` / `android:dev` run `expo prebuild --clean` and a full native build, so do not use them
   per edit. Prebuild again only when `apps/mobile/plugins/**`, `app.config.*`, podspecs or the set of native
   dependencies changed; Swift or Kotlin edits under `apps/mobile/modules/**` need only the incremental build of tier 3;
   a change to the phone's Rust Pen crates (`crates/goat2-mobile-transport`, `crates/goat2-client-ffi`) needs the
   goat-pen-rs artifacts built again with `apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh ios`. On iOS build into the lane's DerivedData folder (`APP_VARIANT=development` for
   every step, Metro included: Xcode build phases read `app.config.ts` again):

   ```sh
   cd apps/mobile
   APP_VARIANT=development EXPO_NO_GIT_STATUS=1 npx expo prebuild --platform ios   # only when native config changed or ios/GOAT2Dev.xcworkspace is missing; add --clean when ios/ was prebuilt for another variant
   APP_VARIANT=development xcodebuild -workspace ios/GOAT2Dev.xcworkspace -scheme GOAT2Dev -configuration Debug \
     -destination 'platform=iOS Simulator,name=GOAT Dev iPhone' -derivedDataPath ~/.cache/goat2/derived/<lane> build
   ```

   `pnpm mobile:dev-client --platform ios` (`scripts/mobile-dev-client.ts`) does this bookkeeping for you. `--check`
   prints one JSON line: Expo's native fingerprint, whether a cached Debug dev client for it exists under
   `~/.cache/goat2/mobile-dev-client/`, whether the device holds exactly that build, whether Metro on the port serves
   this checkout, and `next`, the one step still missing (`ready` means Fast Refresh is live). `--ensure` takes only
   the missing steps: it binds the dev-channel Pen framework, prebuilds with `--clean`, and builds only on a fingerprint
   miss, then installs, boots the shared device, and starts Metro. `--stop` stops the Metro it started. It never opens
   URLs or shuts devices down: open the app with Phone Use, or run the printed `pairedHarness` command (with
   `--route catalog` for dev/components). On Android it builds only on lidge.

   The Android Dev APK comes from lidge (`scripts/android-build.sh`; Android builds run only there,
   `docs/lanes/PART9.md`, and that script cleans on every run, so build it once per native change). Then keep Metro running (`pnpm --filter @goat/mobile dev:client`) and let Fast Refresh
   apply each edit; the paired harness reverses port 8081 for an emulator. Look at a component on its own on the
   dev-only UI components screen (`--route dev/components`, Debug builds only), pass `--keep-device` so the
   simulator stays booted between harness runs, and cover logic with `pnpm --filter @goat/mobile test`. Tier 1 to 3 captures are
   for you, never PR evidence, and `--keep-device` is only for iterating: at the end of the task still run
   `xcrun simctl shutdown <UDID>` on the simulator you booted (never `shutdown all`) and quit the emulator (`AGENTS.md` section 8).
2. **Tier 2, native Android views** (Kotlin under `apps/mobile/modules/*/android`). Check them on the JVM first:
   several modules already run Robolectric (`./gradlew :<module>:testDebugUnitTest`, on lidge like every Android
   build). For pixels, Roborazzi screenshot tests (`verifyRoborazziDebug`, `recordRoborazziDebug` for an intended
   change) replace emulator rebuild cycles; the repo has no Roborazzi setup yet, so the PR that adds native Android
   views adds it.
3. **Tier 3, native iOS code** (Swift under `apps/mobile/modules/*/ios`). Run the tier 1 `xcodebuild` again: the
   same `-derivedDataPath` makes it incremental. Never `xcodebuild clean` or delete that folder between tweaks.
   swift-snapshot-testing and HotReloadKit are not set up in the repo today; use them once a PR adds them.
4. **Tier 4, evidence, once per pushed head.** Release-only code paths (the #4433 splash crash) run only in a Release
   Hermes bundle, so build the head once in Release for the simulator, still as the Dev variant: the Pen channel
   follows `appVariant` (`apps/mobile/src/features/connection/pairingClipboard.ts`), and the Dev host refuses a
   release-channel phone. Sign ad hoc as `SIMULATOR_SIGNING_SETTINGS` in `scripts/mobile-testflight.ts` does, so Keychain pairing works (#4772):

   ```sh
   cd apps/mobile
   APP_VARIANT=development EXPO_NO_GIT_STATUS=1 xcodebuild -workspace ios/GOAT2Dev.xcworkspace -scheme GOAT2Dev \
     -configuration Release -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' \
     -derivedDataPath ~/.cache/goat2/derived/<lane> ARCHS=arm64 CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- \
     CODE_SIGN_STYLE=Manual DEVELOPMENT_TEAM= PROVISIONING_PROFILE_SPECIFIER= build
   ```

   Do not use `node scripts/mobile-testflight.ts --simulator` here: it builds only the production or preview variant
   on the release Pen channel. Install the app on `GOAT Dev iPhone`
   (`xcrun simctl install <udid> ~/.cache/goat2/derived/<lane>/Build/Products/Release-iphonesimulator/GOAT2Dev.app`),
   then follow the procedure below.

## Procedure

1. Build and install the PR head's Dev app (the tier 4 Release build above) on `GOAT Dev iPhone` (or the
   `goat-dev` emulator), Hermes, as `AGENTS.md` section 8 says. Reuse the shared devices; never create one per task.
2. Start the paired host and open the target screen (one command; it holds until Ctrl-C):

   ```sh
   node scripts/mobile-paired-e2e.ts --platform ios --open-thread simulator
   node scripts/mobile-paired-e2e.ts --platform android --open-bot
   node scripts/mobile-paired-e2e.ts --platform ios --route settings/about
   node scripts/mobile-paired-e2e.ts --platform ios --live-turn            # streams a turn after pairing
   ```

   It clones `goat2-host` (`target/debug` first, else the installed one; `--host-bin` picks another) with its
   `goat2` and `goat2-acp-mcp-bridge` siblings into the scratch `bin/`, builds `goat2-dev-pen` there once, starts
   the host under a scrubbed allowlist environment, seeds it, mints a real `goat2-dev://pair?pen=…` link (the direct
   LAN or Tailscale addresses this Mac has), opens it on the device, accepts the pairing on the host and opens the target. stdout gets one
   JSON line with `hostUrl`, `port`, `dataDir`, `pairUrl`, `pid`, `environmentId`, the pairing `code`, every
   seeded thread with its deep link, and `opened`.
3. Drive and capture through GOAT Phone Use only (`device.open`, then `screen.phone()` in `goat_screen_run`):
   observe, check the populated screen and the changed UI, screenshot. `adb`/`simctl` input is a reported fallback
   (`AGENTS.md` section 8).
4. Upload the target-screen screenshot after every push: `scripts/pr-evidence-upload.sh <pr> <png>`.
5. Ctrl-C (or SIGTERM) the script. It stops the host (SIGTERM, then SIGKILL after 20 s), waits for its Pen node to
   go, removes its `adb reverse` entries, shuts down a simulator it booted (`--keep-device` skips that) and deletes
   the run folder (`--keep` keeps it for a look at `host.log`). Quit an emulator you started,
   and leave simulators you did not boot alone (section 8 names one that is never erased or shut down).
6. After final verification and push, a wave lane runs
   `rm -rf apps/mobile-ios/.build ~/.cache/goat2/derived/<lane>`. Read-only review and audit subagents never run
   `swift build` or `swift test`: they read this lane's results.

## What the seeded host holds

All of it comes from the host's own commands (`create_project`, `start_thread`, `send_input`) answered by the
**Replay (dev)** provider: `scripts/lib/mobile-e2e/replay-acp-agent.ts`, a scripted ACP agent registered as a local
`acpRegistry` instance. It needs no network and no sign-in. Every built-in provider is saved off before the host starts, so none is probed or
listed (the host still restores the login shell `PATH` and real `HOME`, so only the data dir is scratch).

| `--open-thread` key | Thread | Shows |
|---|---|---|
| `fix` | Fix flaky pairing retry | thinking, search/edit/terminal tool calls, markdown summary |
| `board` | Release readiness | populated Board plan, members and release events |
| `simulator` | Check Settings on GOAT Dev iPhone | `goat_screen_run` tool calls with a screenshot image |
| `reports` | Collect lane reports | a `<remote_reports>` block and its summary |
| `pr` | Watch PR #4875 checks | PR watch updates |
| `list` | Forty release checks | one numbered list from 1 to 40 with a paragraph after it |
| `limit` | Usage limit recovery | a run that failed on a usage limit (`exceeded retry limit, last status: 429 Too Many Requests`) with its open `usage_limit` request, from the host's real Codex engine against a local app-server fixture (`scripts/lib/mobile-e2e/usage-limit-codex.ts`) |
| `live` | Live turn (with `--live-turn`) | a slow streaming turn while you watch |

The GOAT bot (`--open-bot`) has a conversation listing running and finished work. Fixture text and the replay
script live in `scripts/lib/mobile-e2e/fixtures.ts`; add a turn there when a PR needs a state the seed lacks (a
prompt carries the `match` of its turn).

`--live-turn --live-model codex:gpt-6-luna` runs the live turn on a real cheap model instead; that provider stays on
and uses its own sign-in. `--no-seed` starts empty (only for empty-state PRs), `--no-accept` leaves the pairing
for the phone-side flow under test, `--platform none` is a host-only smoke (seed, invite, verify, stop).

## Pairing path, for debugging

GOAT 2 phones pair only through a Pen link: the phone dials an address from the link (this Mac's LAN or Tailscale
address and the scratch Pen node's direct port), the host raises a pairing with a six-digit code, and the harness
answers it. Android emulators reach the Mac's LAN address through their NAT (not yet proven with this harness on an
emulator); `adb reverse` covers Metro (8081) and the host port. A link that never reaches the host usually means the phone is on another network or the Dev app is a
release build (Dev and release Pen channels refuse each other).

## Checks for changes to the harness

`node --test scripts/mobile-paired-e2e.test.ts` (guard, arguments, device commands, deep links, link decoding,
environment, teardown, Replay agent, fixtures) and `node scripts/mobile-paired-e2e.ts --platform none` (real scratch
host: seed, invite, teardown with no Pen node left).
