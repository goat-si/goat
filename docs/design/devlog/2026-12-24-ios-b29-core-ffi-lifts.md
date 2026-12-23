# iOS Build 29: the Bots tab, tab lists and Connect Apps use the shared core

## Goal

iOS shows the same bots, colors, pins, tabs and Connect Apps states as the shared core, and its own copies of those rules
are gone from the app. Google apps stay closed.

## Baseline & Audit Evidence

Baseline is the merge b944312df8 of Build 28 (bba27b6504) into goat2 (8a1c5612e3, with #7165, #7168 and #7170). The only conflict
was two added fields in GoatCoreModels.swift. Both were kept.

- Observed: BotRosterItem did not say which bot is the main one. iOS took the first of the list, and the hydration of
  the shared store sent isOwnedAgent as isMain.
- Observed: the palette existed twice in Swift, and a failed chat counted as needing the person.
- Observed: the baseline had four Swift concurrency warnings from #7165 in the pairing screens.

## Decisions

- **Bindings.** They are generated and git-ignored, so no binding file is in this change. They were generated from this base,
  and the Swift calls were compiled and run against them.
- **Stand-ins.** swift test on a Mac has no Rust core, and Package.swift belongs to another lane. Three small Swift stand-ins
  answer there (#if !canImport(GoatClientCore)). They are not compiled into an app that links the core. The core's own
  fixtures check them.
- **Order.** Members of all computers are sorted by name, as in #7168. iOS grouped them by computer before, so default pins can
  change for a person with several computers. Saved pins and hidden bots stay.
- **Main bot.** BotRosterItem.isMain is new. An older saved roster does not have it, so the first bot of each computer is
  taken there until the computer connects.
- **Status.** A failed chat no longer needs the person. A queued chat whose workspace failed is not working. An archived chat
  counts for nothing.
- **Cost.** The layout asks the core only when names, membership, pins or hidden bots change. For 200 bots on 20 computers one
  layout took 2.1 ms and a change of status 0.2 ms (median of 100, debug Swift with the release core, on a Mac).
- **Colors.** A hex code without its mark is not a color, as in the core. A color that cannot be read is zinc on member faces.
  GOAT's own head keeps the theme's ink for it, because a test of #7165 asks for that.
- **Rooms.** listBotRoomsJSON calls the core. No iOS screen lists rooms yet.
- **Signed-out accounts.** iOS follows signedOutAccountRule. A sign-in now names the first signed-out account.
- **Reminder dot.** It leaves out an app that is switched off, although the core counts it, because the screen says that turning an app off
  ends the reminder. An app that only waits for consent does not light it either, because its words ask for a sign-in.
- **Google rules.** They come from project_connect_apps_json for the computer, each bot, a bot that is not listed and each provider. A
  plan without a provider and a tier now gets the careful question. googleDisconnectPurgeConfirmationUIImplemented is still
  false.
- **Demo.** The preview bot "Builder" is "Site Builder", so a working bot still shows below the pins.

Changed test expectations, each after a shared rule: the order of the demo bots (three files), a hex code without its mark, an
app without a sign-in (rule D), and unproven Google plans.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_ios_b29_l3_core_ffi_lifts | iOS-B29-L3 | this entry | 6bee5d93ef plus this file (2026-12-24) |

Swift lines against b944312df8:

| Part | Added | Removed | Net |
|---|---|---|---|
| Sources | 763 | 418 | +345 |
| of that, stand-ins left out of the app | 242 | 0 | +242 |
| Sources in the app | 521 | 418 | +103 |
| Tests | 409 | 50 | +359 |

## Verification Proofs

Observed on 6bee5d93ef.

| Check | Result |
|---|---|
| swift build --build-tests | 0 errors, 0 warnings |
| swift test | 6,469 XCTest, 89 skipped, 0 failures. 871 Swift Testing, 0 failures |
| The same on the baseline | 6,442 and 871, 0 failures |
| xcodebuild for generic iOS, without the core | passed, 0 warnings |
| build-goat-pen-rs.sh macos | passed, bindings generated |
| swift test linked with the real core, in a scratch copy | every suite of this change passes, rooms included |
| check-native-mobile-ratchets.ts, check-discipline.ts | pass, 0 findings |

The scratch copy linked the core on macOS and had a stub for one UIKit-only helper. In that run 79 other checks failed in
other areas. Some fixtures were missing from the copy, and other Swift code answers differently from the core. They were not
compared with the baseline.

Independent review (Opus 5.6, high) of b232ab2c91: PASS, no P0 or P1. Its P2 (the "Message GOAT" button could open another computer's
main bot first) and four P3 were fixed in 6bee5d93ef with tests. A second round was not needed, so those fixes were not
reviewed again.

- NOT RUN: an iOS build that links the core. The iOS Rust targets are not installed on the build machine.
- NOT RUN: a simulator, a phone, screenshots, live sign-in and CI.

## Open Gaps

1. The integration build has to regenerate the xcframework from goat2 with #7168 and #7170. Older bindings do not compile.
2. Package.swift links the core on iOS only. Linking it on macOS would let the stand-ins go, after the 79 failures are sorted out.
3. An installed app that never worked and has only signed-out accounts reads "sign in again". The core calls it not connected.
4. No native screenshots exist for the changed screens. The pull request needs them.
