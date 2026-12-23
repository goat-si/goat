# iOS Build 26: release

## Goal

TestFlight 1.0.0 (26) of the native iOS app, uploaded before its pull request merges. The lanes and decisions behind it are in
`2026-12-23-ios-b26-central-integration.md`.

## Baseline & Audit Evidence

- Built and uploaded from e03253f0a2, which is 275a85a45f with goat2 617d9bfb92 merged and the review fixes below.
- App Store Connect build 6a174f8f-1c50-48d5-bc2a-0bebc7432c18. Processed as valid and in testing for Internal and GOAT 2 Native
  Beta since 2026-12-23 20:26 KST.
- The first app build whose Rust core has the 1 MiB artifact page (#7112) and sealed push (#7057).

## Size

| Bytes | Build 25 | Build 26 | Change |
|---|---|---|---|
| Signed IPA | 80,646,563 | 85,180,119 | 5.6% larger |
| Archived main binary, stripped | 100,591,568 | 104,725,328 | 4.1% larger |
| App inside the archive | 103,453,171 | 108,437,344 | 4.8% larger |
| Rust library, device slice | 55,732,224 | 56,194,168 | 0.8% larger |
| Rust library, simulator slice | 55,622,728 | 56,087,096 | 0.8% larger |

The growth was not broken down further.

## The merge with goat2

Six iOS files had conflicts, mostly with #7100 (private keys). Both sides are kept. `Localizable.xcstrings` has all 1,740 keys and no
changed value. Four faults had no text conflict:

- **Two new ways to send did not ask about keys.** Sending before a thread has loaded and changing a queued bot message
  went past the check of #7100. Both ask now. A key that is a chip stays in the composer while the computer is away.
- **The bot chat still had a form for secrets.** #7100 removed that form everywhere, because a value is typed only where the site and
  the connection are checked. A bot chat now opens the thread or declines, like the Inbox.
- **`ring` was in the phone's core.** #7057 added it to `goat2-client-core`, and `check-apple-deps.sh` refuses it, because its assembly
  keeps the linker from dropping dead code. No iOS core had been built since. Opening a sealed push now uses
  `aes-gcm`, `hmac` and `sha2`, which the core has anyway. The check is unchanged.
- `GoatBotChatView.swift` had grown past its limit of 600 lines.

## Review

One round by Claude Opus 5.6 at high effort on the commits after review round 2 and on the merge: PASS, no P0 or P1. Its three P2 and
one P3 are fixed. These fixes were not reviewed again.

- A new task saved the whole request it had sent, with a key the person had agreed to send. With a key in it, only the memory keeps it.
- After a lost answer that request was sent again even when the key was gone from the draft. It is now repeated only while the
  draft still shows it. If the first request did arrive, the next one starts a second task.
- A card in a bot chat sent a key from its fields. It refuses now, as a card in a thread does. This is older than Build 26.
- A test waited for a stream's end without letting time pass.

## Verification Proofs

On e03253f0a2, the uploaded commit:

- Rust framework: 2,902 exported functions in each slice, 2,830 in Build 25. `artifact-document` and `too_large` are in both slices and
  in the shipped binary.
- `swift build --build-tests -Xswiftc -warnings-as-errors` passed. Discipline 0 findings, ratchets passed.
- Archive and both Release simulator apps with the core linked: 0 warnings.
- Signed IPA: Apple Distribution, 1.0.0 (26), release Pen channel, signature verified.
- Shared sealed push vectors: 5 of 5 in Rust, with the nine changed envelopes refused.
- Release simulator app of the shipping variant: opens past the splash screen into the live UI, unpaired. No crash report.
- Release Dev variant, paired to an isolated seeded host:
  - The landing page of the I11 report, version 28 with 317,001 bytes and the same hash as the original, fills the screen. Its scenes
    stay in place while the clock in them moves, and the countdown that its last script writes is right. No script error.
  - Left a bot chat three times and came back while the bot wrote. The list was there within 3.0, 1.3 and 1.3 s.
  - An issue link in a conversation opened the issue page in the app.
  - Artifact and thread screens in Light and Dark.

`swift test` on the release Mac, on the merge before the review fixes: 5,997 XCTest with 87 skipped and 4 failures, and 871 Swift
Testing passed. The line limit above was one. `testMachinePurgeEmptiesTheURLCaches` failed under load and passed alone. The other two
fail each time on that Mac, whose macOS 27.2 is a beta: `testTheWorkDotStopsWhenTheAppGoesAway`, known since Build 24, and
`testFailedLoadDoesNotScheduleTimerRetry`, which is new to the list. The code it tests is the same as on 275a85a45f, where it passed on the
integration Mac. After the fixes the 161 tests of the changed parts ran with only those two failures.

## Open Gaps

1. The issue page showed "pull request not found", because the seeded host has no GitHub account. The host uses that text for issues too. A
   real issue was not opened.
2. A key chip sent before the thread has loaded, with the computer connected, is dropped with a note. The person enters it again.
3. A link that names a computer by a name two computers share still opens the first one in two older places
   (`WorkspaceThreadResolution.swift`, `WorkspaceViewModel+Routing.swift`).
4. A bot whose hub is hidden in the fleet may not open its thread from a secret request. Found by reading, not reproduced.
5. Phone Use could not put text into the message box of the bot chat (`unknown_outcome`, twice, nothing arrived). Keys tapped on the
   keyboard arrived. The slow replies were started on the seeded host instead.

NOT RUN: a physical phone, real machines, a real issue, a live voice call, a secret request in a bot chat, and the full `swift test` after the
review fixes on the release Mac.
