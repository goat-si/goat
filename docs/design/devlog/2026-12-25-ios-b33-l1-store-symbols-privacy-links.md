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

## Verification Proofs

- `node --test native/goat-pen-rs/scripts/*.test.ts`: 15 passed on a Mac.
- Native ratchets and discipline: 0 findings.

## Open Gaps

- https://trygoat.ai/support/ answered 404 on 2026-12-25. The app does not link to it. App Store Connect must not name it as the support address either.
- `ITSAppUsesNonExemptEncryption` is false, as before. The app carries its own encryption for the connection to a computer, so the owner should confirm
  that answer for App Store Connect.
