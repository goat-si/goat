# macOS Apple Events permission for the desktop app

## Goal
When a command run by a terminal or coding agent in the macOS app controls another app (for example `osascript` asking
Finder for something), macOS asks the person about that target app and then obeys the answer. Today macOS refuses without
asking.

## Baseline & Audit Evidence
Baseline: `goat2` at `b27963d2f44f`, 2026-12-24. macOS 27.0 (26A5378n), arm64.

### What ships (observed)
- The published Nightly `0.1.0-nightly.20261224.2` (`ff31cda230aa`) is notarized with the hardened runtime on. Its main
  executable claims `allow-jit`, `audio-input` and `camera`. Its Info.plist has no `NSAppleEventsUsageDescription`.
- One path writes the app's Info.plist for every channel: `scripts/build-dev-app.sh`. Release packaging packs that app and
  does not write a second plist. The empty `*.lproj` folders hold no `InfoPlist.strings`, so usage texts are English only.
- `apps/desktop/scripts/sign-macos-ad-hoc.ts` gives `entitlements.mac.plist` to the main executable alone. Host binaries in
  `Contents/Resources/bin` and `<App> Host.app` carry no entitlement.
- In the shipped app only the computer use helper's main executable claims `com.apple.security.automation.apple-events`.

### Reproduction (observed)
Scratch bundles with throwaway bundle ids, signed with Developer ID and the hardened runtime. Process chain as in the app:
main executable, then the real `<App> Host` launcher source, then `zsh`, then the program that asks. The program calls
`AEDeterminePermissionToAutomateTarget` for Finder with prompting off. `tccd` logged this about the responsible app:

| Main entitlements | Usage text | Logged decision |
|---|---|---|
| today's | no | `requires entitlement com.apple.security.automation.apple-events but it is missing` |
| today's | yes | same refusal |
| today's + Apple Events | no | `allow prompt: Allow` |
| today's + Apple Events | yes | `allow prompt: Allow` |

- The child is judged by the app that is responsible for it, and the entitlement alone changes the decision.
- Usage text alone does not help. Apple documents `NSAppleEventsUsageDescription` as required for an app that sends Apple
  events, and the dialog shows it, so both are added.
- Not measured: the `-1743` answer and the dialog. An unanswered permission dialog from before this work was open on the test
  machine. `tccd` handles such requests one after another, so an `osascript` call to Finder waited until its 20 s limit.
  The four calls above also reached their time limit after `tccd` had logged its decision, so the log is the evidence, not
  a return code.
- While a request waited, Finder's main thread waited with it. Further checks must not send events to Finder on a machine
  with an open permission dialog.

## Decisions
1. Add `com.apple.security.automation.apple-events` to `entitlements.mac.plist` only. The four other plists stay as they are.
2. Add `NSAppleEventsUsageDescription` in `scripts/build-dev-app.sh`, which covers Dev, Nightly and Stable. Text:
   "Commands run by terminals and coding agents in GOAT 2 may need to control other apps, such as Finder. After you allow an
   app, those commands can control it without asking again. GOAT 2 also asks System Events what the front window shows when
   you take a snapshot."
3. The checks treat Apple Events like the camera, as a key only the main executable may claim, even when set to false. One
   exception: the main executable of the computer use helper, matched by its exact path under `Contents/Helpers`. The driver
   inside that helper stays refused. The camera has no exception.
   - `scripts/verify-electron-fuses.ts`: the five plists, the helper's plist and every signature in a built app.
   - `scripts/release/verify-binary-format.ts` and `verify-mac-signing.ts`: the signed DMG and ZIP. A release without the
     entitlement or the usage text fails.
   The three allowed helper paths live in `scripts/lib/mac-main-only-entitlements.ts`, shared by both checks, and a test
   compares them with the names in `scripts/build-computer-use-helper.sh`. In the source check only the helper's own plist
   file is exempt. A plist with a nested dictionary is now refused, because keys after it went unseen.
4. No change to how a refusal is shown. `osascript` is expected to write macOS's own message with `-1743` to stderr, which
   already reaches the agent and the person as command output. This was not measured. Computer use has its own guidance.

### Security boundary
- New: after the person allows a target app, every unsandboxed command under GOAT can control that app without asking again.
  The grant is per target app and can be taken back in System Settings > Privacy & Security > Automation. The usage text says so.
- This can reach further than the microphone or camera. A command allowed to control Terminal can run code there, outside
  GOAT's process tree and with Terminal's own privacy grants. macOS names the target app in its dialog, and that answer is
  the boundary.
- No GOAT sandbox covers normal agent sessions today. The Vault fence would deny `appleevent-send`, `lsopen` and
  `job-creation` (`crates/goat2-sandbox/src/macos_vault_fence.rs:27`), but no session runs behind it yet
  (`crates/goat2-host-mesh/src/remote_vault/host.rs:59`). The workspace profile denies by default
  (`crates/goat2-sandbox/src/macos.rs:299`), and covers workflow runs and, when switched on, project scripts.
- A command that failed at once now waits for a person. If nobody is at the Mac, for example when it is driven from a phone,
  the command waits until its own time limit, and the target app may wait with it.
- GOAT's own code: one call sends Apple events, the snapshot's front window text
  (`apps/desktop/src/snapShot/macContext.ts:125`). It runs only on the person's shortcut, with the setting on and
  Accessibility granted, stops after 1.5 s and leaves the text out on failure. macOS may now ask about System Events
  there until the person answers, possibly while they select a region, and the first snapshot may lack its text. This follows OS-TCC in `docs/design/os-side-effects.md`.
- Renderer, GPU, plugin and default helpers, the host and its tools claim nothing new.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/2ac3e56d` | Install/Onboarding Audit Lane F | This entry | code `3bde866503b6`, not landed (2026-12-24) |

## Verification Proofs
- Independent plan audit (Claude Opus 5.6, high): PASS, no P0 or P1. Its three P2 findings are in this entry: the sandbox
  claim, the source of the helper paths, and commands that now wait.
- Failing first, before any change to the plists, the build script or the checks: 18 of 65 tests failed in the four suites
  `scripts/verify-electron-fuses.test.ts` and `scripts/release/verify-{mac-nested-entitlements,release-artifacts,mac-compile-cache}.test.ts`.

- After the change: the same four suites, 65 of 65 passed.
- `node --test scripts/release/*.test.ts apps/desktop/scripts/*.test.ts`: 356 passed, 11 skipped, 1 failed. The failure is
  "split cross-build" in `scripts/release/signpath-workflows.test.ts` (`xwin_args[@]: unbound variable`, macOS's bash 3.2). The
  untouched baseline fails the same way.
- `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD` and the desktop typecheck: no findings.
- Signed bundle: Electron 45.7.0, the usage text lines of `scripts/build-dev-app.sh`, the Host launcher, a stand-in program at
  `Contents/Resources/bin/goat2-host`, signed by `sign-macos-ad-hoc.ts` with Developer ID. `codesign --verify --deep --strict`
  passed, hardened runtime on. `codesign -d --entitlements` shows Apple Events on the main executable and on none of the 15 other
  Mach-O files. `plutil` shows the usage text. The build check and the release check report no issues.
- Independent security code review of `3bde866503b6` (Claude Opus 5.6, high): PASS, no P0, P1 or P2. Twelve single changes to
  the code each made at least one test fail. Its P3 is the universal binary item under Open Gaps.

NOT RUN: a full `scripts/build-dev-app.sh` build, notarization, the computer use helper inside the signed bundle (tests cover its
path), the consent dialog and a real `osascript` answer (see Open Gaps), CI opt-in jobs.

## Open Gaps
- The standalone `goat2-host` service has the hardened runtime, no entitlement and no bundle for a usage text. `tccd` logged
  the same refusal for it. It needs its own decision and is not changed here.
- The consent dialog, Allow, Don't Allow, `-1743`, an unanswered dialog and the first snapshot need a run on a Mac without an
  open permission dialog.
- Some provider CLIs contain scripts that ask Finder or System Events for an app's name (Claude Code 2.1.353 and OpenCode,
  found by the audit). When they run is unknown. Watch for unexplained dialogs, for example during provider sign-in.
- Both checks read the entitlements of one architecture in a universal binary, for the camera too. A key in the other slice
  would pass. The app is arm64 only today. Fix: read each architecture that `lipo -archs` lists.
- The release check does not read entitlements in the server archive. Its binaries are copies of files checked in the app.
