# iOS Build 29: release

## Goal

TestFlight 1.0.0 (29) of the native iOS app with the six Build 29 lanes and the corrected 3D bot faces of #7205. The owner asked for the
upload before #7205 merges. The code of the lanes is in `2026-12-24-ios-native-build29-code-pr.md`.

## Baseline & Audit Evidence

- Archived and uploaded from 588d61ec6c on `pr/ios-native-tf29-build29-ship`. `apps/mobile-ios` is identical to #7205 at 5ba75780d7.
- The Rust sources are those of d3b10e6e8c. goat2 has since changed only host-side contracts among the inputs of the library, so the
  library was not built again.
- App Store Connect build e95ff825-5898-4dd9-90f7-75e6ba5c0969. VALID and in testing for Internal and GOAT 2 Native Beta, confirmed at
  11:51 KST.

## Size

| Bytes | Build 28 | Build 29 |
|---|---|---|
| Signed IPA | 87,314,982 | 88,284,360 |
| Archived main binary | 106,732,592 | 107,605,568 |
| Rust library, device slice | 56,752,464 | 57,678,024 |

## Verification Proofs

- Archive and both Release simulator apps with the Rust core linked: 0 warnings. 3,008 exported functions in each slice, no `ring`.
- Signed IPA: Apple Distribution, 1.0.0 (29), name GOAT2, release Pen channel, privacy manifest with four API categories at the root of
  the app, no TestFlight link, signature verified, dSYM matches the binary.
- Release app on the iOS 27.0 simulator: opens into the live UI. The first connection page shows the 3D face, both ways to sign in and
  the note about the AI provider.
- Release Dev variant of the same code, paired to an isolated seeded computer and driven through Phone Use:
  - The long Korean reply that went blank twice in Build 28 was streamed once. All 13 samples showed text and the app logged no blank feed.
  - 3D faces in the Bots list, the chat header and New bot, where a tap selects a shape.
  - Korean on Bots, Threads, the thread menu, the empty Inbox, the pull request filters, Machines and the signed-out account page.
  - All six Google apps say that they are not supported yet. Gmail has no sign-in button. Other apps keep their actions.

## Open Gaps

1. P2: the Memory page of the Library shows English text in Korean, for example "No notes yet" and "Sync on". The labels of the library
   filter and machine buttons for VoiceOver are English too.
2. The four P2 and two P3 of the review are in the code record.
3. The Rust library has no debug symbols in App Store Connect, so its frames in crash reports have no names.

NOT RUN on 588d61ec6c: the test suites. #7205 reported its own runs on the identical iOS code. Also not run: a physical phone, a filled
Inbox or pull request list, a request opened from a notification through a hub, account deletion, which needs a signed-in account, the
label "Default computer" in Korean, Dark, iPad, and iOS 18 or 26.
