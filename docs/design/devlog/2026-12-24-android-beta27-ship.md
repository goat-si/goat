# Android native Beta .27: fewer redraws, Connect apps, a shut Google gate, and the release

Branch `pr/android-native-beta27`, based on `goat2` at 530909ce44. That is before 3c7479401e (3D bot faces, #7162), which is left out of this Beta
on purpose, as agreed with the lane of the 3D faces.

## Branches

| Source commits | Lane |
|---|---|
| 2f2214628a..e307162ff1, 3 commits | [Fewer redraws, one set of reply rules, small parity gaps](./2026-12-24-and-b27-perf-core-dedup-parity.md) |
| 5956088700 to cbeb640d31, 9 commits | [Connect apps](./2026-12-23-and-apps-hub-connect-apps.md), the Bots header on one row, the Google release gate, named bot colors |

The commits were picked one by one and no file is in both. The second branch later merged the 3D faces (f0902c61b4). That merge and the note after
it (ccc22720da) are not here. What the note says is below.

## Google release gate

A Google app can be connected only when all of these are true.

1. The computer sends `googleAiTransfer.fingerprint`, and the ruling for the bot in use has a fingerprint too.
2. The computer sends `googleDisconnectPurgeSupported` as a real `true`.
3. **New here:** this app has the sheet that says what leaving a Google app deletes. `GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED` in
   `ConnectAppsModels.kt` is `false` until that sheet exists.

Without the third one, an installed Beta .27 would open the apps as soon as a newer computer sent the first two. The computer's answer cannot set it. The change
that adds the sheet turns the constant on and changes `theAppAsItShipsStaysShutWhenANewerComputerSendsBoth`.

Gmail, Calendar, Drive, Docs, Sheets and Slides say "Not available yet" and have no button, on the Connectors page too. The controller asks the gate again before every step
that connects. A Google app that is already connected stays connected.

Two gaps that the review found, closed because an installed copy cannot be corrected later:

- **A pasted return address.** Google names itself in the address. One with a code but no issuer could belong to a Gmail sign-in begun on the computer. While Google is
  shut and the computer has a Google app, it is sent only when this phone opened that sign-in. The phone keeps a digest of each state for ten minutes, as long as the computer
  waits, so this also works after Android closed the app.
- **Leaving a Google app.** Once a computer sends `googleDisconnectPurgeSupported`, sign-out, disconnect and removing an account of a Google app are left to the computer, because
  this app cannot say first what is deleted. No computer sends it today, so nothing changes yet.

## From the second lane's last note

- **Confirmation dialogs.** Every `AlertDialog`, `confirmButton` and `onConfirm` handler of the app was read. None clears its prompt before the value is used.
- **Named bot colors.** Web and the computer save the name of a color, the phone read only a hex. It takes the 11 names of `packages/bot-face/src/shapes.ts` now. On a dark
  theme a color below 3:1 is made lighter until it reaches 3:1.

## Size of the change

Main Kotlin code against the base: 3,262 lines added, 925 removed (+2,337). The first lane alone removes more than it adds (-456, with the 684 lines of
`GoatBotReplySanitizer.kt`). Connect apps is new code.

## Review

Independent review (claude-opus-5-6, high, reading only), two rounds.

- Round 1 of 30c853b005: PASS. Four P2, five P3. Two P2 are the gaps above, fixed in 865e194c44 with one P3.
- Round 2 of 865e194c44: PASS. One P2, three P3. The P2 (the phone forgot its sign-ins after a restart) and two P3 are fixed in 0ab35912dc, which no reviewer has read.

## Proofs (observed 2026-12-24)

- JDK 17, the test tasks CI runs, with stub bindings, on 0ab35912dc: preview 4,925 unit and 678 Compose tests, dev and production 4,925 and 676. 0 failed,
  13 unit tests and 1 Compose test skipped in each.
- An earlier preview run, on 30c853b005 while the Rust libraries were being built, had 5 failures in `Beta24ThreadOpenScreenTest`, a screen this Beta does not
  change. They wait for delays on the main thread. They passed alone and in both full preview runs after it. The cause was not found.
- Failed without the change, pass with it: the two tests of the new constant and the three of the review fixes.
- With the real bindings and a Linux build of the Rust library from the same crates: 81 tests of bot replies and running turns, 0 failed. Three of them were a scratch test
  that is not in the repository. It compared `sanitize_assistant_reply` and `is_suppressed_assistant_message` with the 78 markers and the 17 answers after an echo in
  `botNotifyDedup.parity.json`. Three markers followed only by a leaked block count as silent, as the core documents.
- 45 other tests fail with the real bindings and pass with the stubs. 43 open the sign-in vault again in one process with another folder, which the library refuses. Two
  in `Beta18OmittedOutputsTurnCardsTest` expect the stub: one counts calls of a hook that the real path does not use, one expects a Kotlin code block with only
  `NO_REPLY` to show, which the library hides. The code behind both is older than this Beta.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings. The largest changed Kotlin file has 786 lines.

## Release

`goat2-native-android-v0.1.0-beta.20261224.27`, published on 2026-12-23 19:38 UTC, before the pull request was opened, as the coordinator asked.
Built from 0ab35912dc, version code 29967570, the same signing key as Beta .26.

| APK | Beta .26 | Beta .27 | Rust library before | Rust library now |
|---|---|---|---|---|
| arm64-v8a | 55.4 MB | 55.7 MB (+0.5%) | 35,291,464 bytes | 35,301,352 (+9.7 KiB) |
| armeabi-v7a | 44.5 MB | 44.7 MB (+0.6%) | 24,386,184 bytes | 24,382,632 (-3.5 KiB) |
| x86_64 | 61.4 MB | 61.6 MB (+0.4%) | 41,195,848 bytes | 41,213,192 (+16.9 KiB) |
| x86 | 64.9 MB | 65.2 MB (+0.4%) | 44,860,728 bytes | 44,881,400 (+20.2 KiB) |

- The Rust libraries and the Kotlin bindings were built from the crates at 530909ce44, with #7146, #7149, #7157 and #7164. No commit of this Beta changes a crate.
- Built with the real bindings and `-PgoatRequireNativeFfi=true`. APKs and all their libraries are aligned for 16 KB pages. Each APK has all 14 functions of the
  terminal library and both reply functions.
- The files were downloaded again before publishing, and from their public addresses without an account after it. They are identical to the local builds.
- AS-01 stays open: no `google-services.json`, so this build has no push. The release notes say so.

NOT RUN: any start of these APKs on a device or emulator, the update from Beta .26, pairing, a real sign-in from Connect apps, a computer that sends
`googleDisconnectPurgeSupported`, a physical phone, a check of the new sentences by native speakers, and the full unit suites with the real bindings. `goat-dev` was free when it was
opened. Beta .26 was installed over Beta .25 there. Then GOAT reported the device as paused (first `sidecar_transition`, then `device_paused`), and only a person can end that.
Beta .27 was not installed. The screenshots are headless renders.

## After the release

`goat2` at ba693127af was merged before the pull request landed, with the 3D bot faces (#7162). The published APKs do not have them. Three files conflicted, and both sides are
kept: `BotRosterModels.kt` has the shared reply rules and the input of the faces, `MemberBotEditorSheet.kt` and `BotsNewBotSheet.kt` draw the 3D faces with a color that is readable
on the theme. The code of the Bots tab, the faces and the editor equals the merge that the second lane had tested (f0902c61b4). No independent reviewer has read this merge.

Proofs on 9ebc40a68c, JDK 17, stub bindings: preview 4,963 unit and 699 Compose tests, 0 failed, 14 and 1 skipped. Ratchets 0 / 0 / 0, `check-discipline.ts` 0 findings.
NOT RUN on the merge: the dev and production variants, a build with the real bindings, and any device.

## Open

- **Start and update this build on `goat-dev`.** See NOT RUN.
- Every address on `googleapis.com` counts as Google. A connector for BigQuery or Maps that someone added by hand is shut too, and once it is turned off from the phone
  only the computer can turn it on again.
- The checks use the last answer of the computer. A Google app added there a moment ago is not known yet.
- Turning a Google app off sends `enabled: false` and no sign-out. The computer must not delete data on that call.
- With a computer that does not send `tabsComplete`, a closed browser tab can stay in the list until the connection starts again. The web client has the same rule.
- The line of a thought can stop at half a link or tag when its first 2,000 characters are nearly all markup.
- The connectors answer is read on the main thread. The cost was not measured.
- What the phone keeps about connectors stays when a computer is removed.
- The limits each lane lists in its own entry.
