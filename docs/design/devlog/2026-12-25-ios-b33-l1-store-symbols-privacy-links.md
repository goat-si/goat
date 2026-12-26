# iOS Build 33, lane 1: symbols, permission texts and legal links

## Goal

- App Store Connect no longer reports a missing dSYM for `GoatClientCoreFFI.framework`, and crash reports name Rust functions and lines.
- The iPhone Camera opens the pairing code of a computer in the app.
- Permission questions appear in the language of the phone.
- A legal, privacy or account deletion page that does not load gives a reason, a retry and a contact.

## Baseline & Audit Evidence

Base 009d00126f. Findings of the App Store Connect upload of Build 31 and of the audit AUDIT-PreLaunch-1.

| Finding | Cause |
|---|---|
| No dSYM for `GoatClientCoreFFI.framework` | The framework wraps a static archive. Xcode links that code into the app and embeds an empty placeholder binary in its place, with a UUID made during the archive. No dSYM prepared earlier can match it. |
| Rust frames without lines | The `release-mobile` profile has no debug info. |
| Camera does not open `goat2://pair?...` | The shipping app registered `goat2-native` only. |
| Release build without the Rust core | `Package.swift` leaves a missing core out without a word, and the app then never reaches a computer. |
| Live Activities declared | `NSSupportsLiveActivities` was set, but the widget extension that draws them is not embedded. |
| Permission texts in English only | There was no `InfoPlist` catalog. |
| Legal page | Its text was English only. It stayed blank, with a spinner that did not end, when the first request led to another website or got an empty answer. |
| Account deletion and the privacy link of the Google question | Both left the app for Safari, so the app could not notice a page that fails. |

The archive was reproduced with a stand-in library on Xcode 27.0. As a static framework, the app held a `Frameworks/` entry whose UUID had no dSYM.
As a static library, nothing was embedded and the app's dSYM covered the library.

## Decisions

- **Static library in place of the framework.** This removes the binary without symbols. A second module map at the top of `Headers` would collide with
  GhosttyKit's, so the headers have a folder of their own. The macOS slice is a library too, because an
  xcframework cannot hold both kinds.
- **Line tables only in the Apple builds.** The build script sets them for its Apple targets. `Cargo.toml` is unchanged, because the Android libraries use the
  same profile.
- **Lines need the Mac that built the core.** dsymutil reads them from `target/`. An archive made on another Mac has the function names only.
  `apps/mobile-ios/scripts/check-archive-symbols.sh` warns about that, and fails for a binary without a dSYM or an app without the Rust core.
- **`goat2` in the shipping app.** The React Native app and the production cutover register `goat2` too. With two of them on one phone, iOS picks the app.
  Links the app makes for itself keep `goat2-native`.
- **Release without the core is a compile error**, on devices and simulators. Debug builds and `swift test` still work without it.
- **Account deletion and the privacy policy open in the app**, in the page that Legal already used. The browser button is still there.
- **Contact address.** pos090001@gmail.com, which the privacy policy and the deletion page on trygoat.ai name.
- The Google apps stay closed. `googleDisconnectPurgeConfirmationUIImplemented` is still false.
- The privacy manifest is unchanged. It covers user defaults, file timestamps, boot time and disk space.

- **A page has 20 seconds.** After that the document stays if it has arrived, and otherwise the page gives the reason and the retry.

## PR/Branch Ledger

| Branch | Lane | Base |
|---|---|---|
| `goat2_ios_b33_l1_store_dsym_privacy_hygiene` | iOS Build 33, lane 1 | 009d00126f |

## Review

Independent review of 33eb4a35d4 by Claude Opus 5.6 at high effort, reading only: PASS, 0 P0, 0 P1, 1 P2, 9 P3. The P2 was that
`ios --with-macos` always failed, because an xcframework cannot hold libraries and frameworks. The P2 and the nine P3 are addressed in e3cec2379d.
No second round was held for those fixes.

## Verification Proofs

On e3cec2379d unless a line names another commit. Two Macs, both under heavy load for most of the time.

- `swift build --build-tests -Xswiftc -warnings-as-errors`: 0 warnings.
- `swift test` without the three link tests of `Build26NewTaskListInboxTests` that wait for a mouse-up:
  - 33eb4a35d4: 7,074 XCTest, 94 skipped, 0 failures. 915 Swift Testing passed.
  - e3cec2379d: 7,074 XCTest, 94 skipped, 2 tests failed. 917 Swift Testing passed. The two are
    `Build31HistoryOscillationTests.testARefreshAfterTheStoreLostTheThreadReadsItAgain` and `ComposerSecretScannerTests.testTimeGrowsWithTheTextOnly`. This
    change does not touch the code they cover. Each passed 5 of 5 alone. On the second Mac the first one failed once more, and then the suites
    of both passed three times at a lower load. Load as the cause is likely, not proven.
- The new tests on the plist, config, extension and project files of the base: 6 fail. Without the line that reports a page that leads elsewhere,
  `aPageThatLeadsElsewhereIsNotLeftBlank` fails (33eb4a35d4).
- `node --test native/goat-pen-rs/scripts/*.test.ts`: 16 passed. Native ratchets and discipline: 0 findings.
- Compile for the generic iOS Simulator destination, warnings as errors: passed. Nothing was booted.
- Release build for iOS without the Rust core: stops, and the only error is the one of `ReleaseCoreGuard.swift`.
- `build-goat-pen-rs.sh ios --with-macos`: three static libraries of about 64.5 MB, 3,144 exported functions each, line tables verified for device and
  simulator. Sync and `sync --check`, `check-host` and `check-macos` passed.
- Unsigned Release archive of `GOAT2Native` for iOS devices, with the Rust core:
  - `check-archive-symbols.sh`: ok, 1 binary with its dSYM. There is no `Frameworks` folder.
  - `atos` resolves a Rust address to its file and line in `goat2-client-core`.
  - Schemes `goat2-native` and `goat2`, name GOAT2, no `NSSupportsLiveActivities`, the privacy manifest is in the app, and the camera text is there in nine languages.
- The legal error page was drawn on macOS and looked at: English and German in Light, Korean in Dark.

NOT RUN: a signed archive and an upload to App Store Connect, so Apple has not confirmed yet that the warning is gone. A Camera scan on a phone. The pages
and permission questions on a simulator or phone. VoiceOver. The opt-in CI jobs.

## Open Gaps

- https://trygoat.ai/support/ answered 404 on 2026-12-25. The app does not link to it. App Store Connect must not name it as the support address either.
- `ITSAppUsesNonExemptEncryption` is false, as before. The app carries its own encryption for the connection to a computer, so the owner should confirm
  that answer for App Store Connect.
- The archive prints one new warning: the umbrella header of GhosttyKit does not include `GoatClientCoreFFI.h`. Xcode puts the headers of both libraries into
  one folder, and GhosttyKit's module map claims that folder. The build and the app are not affected.
- `CURRENT_PROJECT_VERSION` is still 31. The release step sets the build number.
