# Android Beta .29: nine languages, several accounts, a steady thread, and the release

Branch `pr/android-native-beta29`, based on `goat2` at 895d5ac1c8. That base has the sealed secret answers (#7231), the cloud agent screens (#7232) and the fix for
bot faces that stop in the middle of a reply (#7217).

## Branches

Merged in this order, without a conflict.

| Head | Lane |
|---|---|
| ff8a6155a9 | [The open P2 of Beta .28](./2026-12-24-android-b29-stability-p2.md) |
| e9fdec8b8f | [Nine languages, the name GOAT2, and a lost web page renderer](./2026-12-24-android-b29-l2-ko-l10n-webview.md) |
| 25481b9e4b | [Several accounts of one provider](./2026-12-24-android-b29-l3-multi-account-ux.md) |
| 05b8b5fa7b | [The reader's place in a thread, and the composer during tool calls](./2026-12-24-android-b29-l4-scroll-composer-ux.md) |

## Done while joining them

- `ModelPickerAccounts.kt` takes the screen reader label "Use account ..." from the resources.
- The composer of a thread had its three sentences in Korean and English only. `ComposerPlaceholder` now names the string resource of each, and the field looks it up. The
  state behind the field still compares by value, so tool calls do not compose it again.
- The 1Password accounts page of #7231 came after the lane that renamed the app, and still said "GOAT 2". It says GOAT2 now, and the naming test reads the file.

## What stays shut

`GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED` is `false`. Gmail, Calendar, Drive, Docs, Sheets and Slides cannot be connected.

## Review

Independent review (claude-opus-5-6, high, reading only) of 895d5ac1c8..f9e2c3cbc0: PASS. No P0 or P1, four P2, four P3. It looked at the last fixes of each lane, which no
review had read, and at the files that two sides changed. After it only two test assertions and this entry changed.

- P2, fixed in 087e334e9a: the required suite did not prove which sentence a placeholder shows.
- P2, taken into the release steps: the production bundle is built without the values of the signing key, and both release builds ask for the libraries of all four ABIs.
- P2, not followed: the repository asks for `ci:mobile` on the exact head. The coordinator told this branch to use no `ci:*` label and to rely on the fast checks and the local suites.
- P3, fixed in 087e334e9a: the test that counts 0 compositions during tool calls never showed that the counter works.
- P3, open: a request that no Inbox list has can be recorded under two names of one computer. An answer by its id alone is then refused. Found by reading the code.
- P3, open: the 1Password accounts page (#7231) has Korean and English text only. The other seven languages show English.

## Proofs (observed 2026-12-24)

JDK 17, stub bindings, on 087e334e9a:

| Variant | Unit | Compose | Failed | Skipped |
|---|---|---|---|---|
| preview | 5,194 | 729 | 0 | 23 |
| dev | 5,194 | 727 | 0 | 23 |
| production | 5,194 | 727 | 0 | 23 |

- `:app:contactSheetPreviewDebug --tests '*Beta29*'`, not part of the required suite: 10 tests, 0 failed. NOT RUN: the task in full, which has recorded failures on `goat2`.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- The four Rust libraries and the Kotlin bindings are built anew for this release, because #7231 changed `crates/goat2-client-ffi`. Their checks are in the release notes.

## Release

The signed APKs and the production bundle are built from the head of this branch after the merge. The tag, the version code, the checksums and the check of the bundle are in the
notes of `goat2-native-android-v0.1.0-beta.20261224.29`.

No `google-services.json` is on the build computer, so the release has no push.

NOT RUN: any start on a device or emulator, the update from Beta .28, pairing, a real second account, TalkBack, an upload to Google Play, `ci:mobile`, a check of the new
sentences by native speakers, and the full JVM suites with the real Rust library. The screenshots are headless renders.
