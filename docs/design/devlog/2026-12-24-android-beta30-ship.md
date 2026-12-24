# Android Beta .30: one tab per provider, bot chats that open as Bot Chat, and the release

Branch `pr/android-native-beta30`, based on `goat2` at b27963d2f4. That base has Beta .29 (#7243) and #7193.

## Branches

Merged in this order, without a conflict.

| Head | Lane |
|---|---|
| d1ba0c13ec | [One provider tab with an account menu, and Korean copy](./2026-12-24-android-b30-l1-account-dropdown-ko.md) |
| 997fcf012b | [A bot's own chat opens as Bot Chat](./2026-12-24-android-b30-l2-bot-thread-routing.md) |

## Done while joining them

- "Enter link manually" on the pairing page opened the Advanced section, but its field stayed below the screen without the cursor, so the tap seemed to
  do nothing. The page scrolled to its old end, before the section had its new height. Now the field gets the cursor first, and the page scrolls after the
  next frame. A second tap comes back to a field that is already open. The button is only there when the camera cannot be used.
- Two tests in `FirstConnectionFaceTest` cover it, one of them with the keyboard open. Both failed before the fix because the field had no cursor.

## What stays shut

`GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED` is `false`. Gmail, Calendar, Drive, Docs, Sheets and Slides cannot be connected.

## Review

Independent review (claude-opus-5-6, high, one round, reading only) of b27963d2f4..609d343196: PASS. No P0, P1 or P2, six P3. It looked at 4bb8ed7556 and 33db59108d,
which no review had read, at the pairing change and at the joined code. After it only tests and this entry changed.

- Fixed in 2602aa8ee3: a new test used a sample address that could be a real mailbox. The samples are at example.com now.
- Fixed in 2602aa8ee3 in part: a test enters a link by hand while the greeting face is visible. Closing the section during the reveal has no test.
- Open: on a directly connected computer, a tap in the short time between a new bot tab's thread and the bot's new tab list opens the previous chat.
- Open: two accounts named by addresses with the same first letter and domain look the same in the picker, apart from the dot.
- Open, suspected: "Enter link manually" a second time, with the field focused and the keyboard hidden, may not bring the keyboard back.
- Open: closing the Advanced section within one frame of the tap makes the next opening take the cursor as well.

## Proofs (observed 2026-12-24)

JDK 17, stub bindings, on 2602aa8ee3:

| Variant | Unit | Compose | Failed | Skipped |
|---|---|---|---|---|
| preview | 5,258 | 732 | 0 | 23 |
| dev | 5,258 | 730 | 0 | 23 |
| production | 5,258 | 730 | 0 | 23 |

- The first run stopped at the production compile, because the Kotlin daemon ran out of its 6 GB while it compiled dev and production at once. Production then ran alone.
- `:app:contactSheetPreviewDebug --tests '*Beta29*' --tests '*Beta30*'`: 13 tests, 0 failed. NOT RUN: the task in full.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- The four Rust libraries and the Kotlin bindings are built anew for this release. Their checks are in the release notes.

## Release

The signed APKs and the production bundle are built from the head of this branch. The tag, the version code, the checksums and the checks are in the notes of
`goat2-native-android-v0.1.0-beta.20261224.30`.

No `google-services.json` is on the build computer, so the release has no push.

NOT RUN: any start on a device or emulator, the update from Beta .29, pairing, a real second account, a bot chat on a live computer, TalkBack, an upload to Google Play,
`ci:mobile` (the coordinator asked for no `ci:*` label, although the repository's rules ask for it), a check of the new sentences by native speakers, and the full JVM suites
with the real Rust library. The screenshots are headless renders.
