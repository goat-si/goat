---
name: test-goat-mobile
description: "Verify the native GOAT 2 phone apps (apps/mobile-ios, apps/mobile-android) on the iOS Simulator or Android emulator against an isolated, seeded GOAT Dev host: boot it with scripts/mobile-paired-e2e.ts, pair the shared GOAT Dev iPhone or goat-dev emulator over a real Pen link, open the screen under test, drive it with GOAT Phone Use and capture PR evidence. Use for every native mobile change that needs simulator or emulator proof, and whenever a mobile screenshot must show real data."
metadata:
  short-description: "Paired mobile E2E: isolated GOAT Dev host, seeded data, real pairing, target screen evidence."
---

# Test GOAT Mobile against an isolated GOAT Dev host

Every Simulator and emulator check pairs the phone to its own scratch **GOAT Dev** host started by
`scripts/mobile-paired-e2e.ts`. The host lives in `~/.cache/goat2/scratch/mobile-paired-e2e/<run>/.goat2-dev`
(the Dev Pen channel the Dev app pairs with), so a run never reads or writes a live data home (`~/.goat2`,
`~/.goat2-dev`, `~/.t3`, any `userdata`) and never pairs the phone to the machine's real GOAT. The script refuses
any other data dir.

The React Native app this skill first covered is archived (tag `archive-rn-mobile-legacy-20261223`).

## Evidence rule

A landing, splash, sign-in or empty first screen is **not** PR evidence for a mobile UI change. Every mobile UI PR
captures the **screen the PR changed**, populated: the thread, the GOAT Bot chat, the Settings page or the sheet itself.
Upload it in Light and Dark from the current head (`AGENTS.md` section 8). When the screen is not reachable in the app yet,
render it headless from the head and label it headless.

Capture the initial **untouched resting `y = 0`** frame first: do not pull down or scroll before shooting, so a missing or
doubled top inset stays visible. When a PR touches headers, tabs, rails or insets, also check a pre-iOS 26 fallback, a narrow
width (`<318pt`) or an Android foldable or cutout layout, whichever applies.

## Iterate fast, then capture evidence once

Never run a `clean`, IPA or signed APK build for a UI tweak, and build an unchanged native layer at most once: read the logs
before you retry (`AGENTS.md` section 8).

- **iOS (`apps/mobile-ios`, SwiftUI):** incremental Debug builds into one DerivedData folder, or headless snapshot tests.

  ```sh
  # from apps/mobile-ios; reuse -derivedDataPath and never clean between tweaks
  xcodebuild -scheme <Scheme> -configuration Debug \
    -destination 'platform=iOS Simulator,name=GOAT Dev iPhone' \
    -derivedDataPath ~/.cache/goat2/derived/<lane> build
  swift test --filter <SnapshotTest>
  ```

- **Android (`apps/mobile-android`, Jetpack Compose):** headless Robolectric renders, or an incremental install.

  ```sh
  # from apps/mobile-android
  ./gradlew :app:testDevCutoverDebugUnitTest --build-cache
  ./gradlew :app:installDevCutoverDebug --build-cache
  ```

A change to the Rust client core (`crates/goat2-client-ffi` and the crates it uses) also needs new artifacts from
[`native/goat-pen-rs`](../../../native/goat-pen-rs/README.md) before the app build.

## Procedure

1. Build and install the PR head's Dev cutover app on `GOAT Dev iPhone` or the `goat-dev` emulator: the `GOAT2DevCutover`
   target on iOS, the `devCutover` flavor on Android. Those two register the `goat2-dev` scheme and the Dev Pen channel the
   harness uses. Reuse the shared devices; never create one per task.
2. Start the paired host and open the target screen (one command; it holds until Ctrl-C):

   ```sh
   node scripts/mobile-paired-e2e.ts --platform ios --open-thread simulator
   node scripts/mobile-paired-e2e.ts --platform android --open-bot
   node scripts/mobile-paired-e2e.ts --platform ios --route settings/about
   node scripts/mobile-paired-e2e.ts --platform ios --live-turn            # streams a turn after pairing
   ```

   It clones `goat2-host` (`target/debug` first, else the installed one; `--host-bin` picks another) with its `goat2` and
   `goat2-acp-mcp-bridge` siblings and the Dev Pen node `goat2-dev-pen-rust` into the scratch `bin/` (build it with
   `cargo build -p goat2-pen-cli --bin goat2-dev-pen-rust`; `--pen-bin` picks another), starts the host under a
   scrubbed allowlist environment, seeds it, mints a real `goat2-dev://pair?pen=…` link (the direct LAN or Tailscale
   addresses this Mac has), opens it on the device, accepts the pairing on the host and opens the target. stdout gets
   one JSON line with `hostUrl`, `port`, `dataDir`, `pairUrl`, `pid`, `environmentId`, the pairing `code`, every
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
| `visual` | Pairing report visual | a live visual named Report |
| `links` | Lane results with thread links | a summary with links to other threads |
| `list` | Forty release checks | one numbered list from 1 to 40 with a paragraph after it |
| `gallery` | Pairing screens, step by step | four images of the project in one message, for the full-screen viewer (`1 / 4`) |
| `limit` | Usage limit recovery | a run that failed on a usage limit (`exceeded retry limit, last status: 429 Too Many Requests`) with its open `usage_limit` request, from the host's real Codex engine against a local app-server fixture (`scripts/lib/mobile-e2e/usage-limit-codex.ts`) |
| `live` | Live turn (with `--live-turn`) | a slow streaming turn while you watch |

The GOAT bot (`--open-bot`) has a conversation listing running and finished work. With `--bot-artifact` it also makes a real artifact
and names it in a long reply, below the height at which a phone folds the reply. With `--bot-files <folder>` it also attaches copies of
up to 8 files to another reply through the real `attachment.deliver`; use files without personal data. Fixture text and the replay
script live in `scripts/lib/mobile-e2e/fixtures.ts`; add a turn there when a PR needs a state the seed lacks (a
prompt carries the `match` of its turn).

`--live-turn --live-model codex:gpt-6-luna` runs the live turn on a real cheap model instead; that provider stays on
and uses its own sign-in. `--no-seed` starts empty (only for empty-state PRs), `--no-accept` leaves the pairing
for the phone-side flow under test, `--platform none` is a host-only smoke (seed, invite, verify, stop).

## Pairing path, for debugging

GOAT 2 phones pair only through a Pen link: the phone dials an address from the link (this Mac's LAN or Tailscale
address and the scratch Pen node's direct port), the host raises a pairing with a six-digit code, and the harness
answers it. Android emulators reach the Mac's LAN address through their NAT (not yet proven with this harness on an
emulator); `adb reverse` covers the host port. A link that never reaches the host usually means the phone is on another network or the Dev app is a
release build (Dev and release Pen channels refuse each other).

## Checks for changes to the harness

`node --test scripts/mobile-paired-e2e.test.ts` (guard, arguments, device commands, deep links, link decoding,
environment, teardown, Replay agent, fixtures) and `node scripts/mobile-paired-e2e.ts --platform none` (real scratch
host: seed, invite, teardown with no Pen node left).
