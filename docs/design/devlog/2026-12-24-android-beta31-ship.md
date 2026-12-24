# Android Beta .31: the provider mark in tall composers, the iOS Build 30 findings, and the release

Branch `pr/android-native-beta31`, based on `goat2` at 44a307a0a7. That base has Beta .30 (#7262) and the Android reply marks and themes (#7252).

## Branch

Merged without a conflict.

| Head | Lane |
|---|---|
| 0640722270 | [Provider mark in tall composers, and the iOS Build 30 findings](./2026-12-24-android-b31-l1-composer-logo-qa-parity.md) |

## Done while joining it

- A machine in the @ menu of Bot Chat was described with the English word "Machine". The lane's last commit had taken its translation away. It is
  translated again in 0df8670649, and the test for that menu failed before the fix.
- The test of the jump button in Bot Chat now runs in Light and in Dark.

## What stays shut

`GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED` is `false`. Gmail, Calendar, Drive, Docs, Sheets and Slides cannot be connected.

## Review

Independent review (claude-opus-5-6, high, two rounds, reading only): PASS. Round one read 041749b9dc..d95ee7e85b, which no review had read, and the
joined code 44a307a0a7..d456b9407b. It found no P0 or P1, one P2 and four P3. Round two read the fix of the P2 in 0df8670649 and found nothing.

- Fixed in 0df8670649 (P2): the word "Machine" above.
- Open (P3): declining a secret stays silent when the phone itself could not tell which request was meant. The request stays in the list.
- Open (P3): a file named exactly as a text of the app, such as "Files", or a skill described with such a word is shown translated in the composer menus.
- Open (P3): TalkBack reads the model button in English in seven of the nine languages. It is older than this branch, but a tall composer now shows no name.
- Open (P3): the title of a removed machine's page changes to "Environment" while the page closes.

## Proofs (observed 2026-12-25)

JDK 17, stub bindings, on 0df8670649, every test task executed and none taken from the build cache:

| Variant | Unit | Compose | Failed | Skipped |
|---|---|---|---|---|
| preview | 5,311 | 733 | 0 | 24 |
| dev | 5,311 | 731 | 0 | 24 |
| production | 5,311 | 731 | 0 | 24 |

- The three variants ran one after the other, so the Kotlin daemon never compiled two of them at once.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- `Beta31ComposerLogoTest` and `Beta31QaParityTest` write the composers and the Bot Chat in Light and Dark while `AND_B31_RENDER_DIR` is set.
- `crates/goat2-client-core` and `crates/goat2-contracts` changed on `goat2` after Beta .30, so the four Rust libraries and the Kotlin bindings are built anew.

## Release

The signed APKs and the production bundle are built from the head of this branch. The tag, the version code, the checksums and the checks are in the notes of
`goat2-native-android-v0.1.0-beta.20261224.31`.

No `google-services.json` is on the build computer, so the release has no push.

NOT RUN: any start on a device or emulator, the update from Beta .30, pairing, a message sent offline or steered on a live computer, TalkBack, an upload to Google
Play, `ci:mobile` (the coordinator asked for no `ci:*` label, although the repository's rules ask for it), a check of the new sentences by native speakers, and the
full JVM suites with the real Rust library. The screenshots are headless renders.
