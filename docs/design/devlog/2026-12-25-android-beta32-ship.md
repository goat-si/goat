# Android Beta .32: the model name in tall composers, goal controls at the top, and the release

Branch `pr/android-native-beta32`, based on `goat2` at 3cf5ebd1fd. That base has Beta .31 (#7276), the pairing text (#7265) and the bot face moves (#7249).

## Branch

Merged without a conflict.

| Head | Lane |
|---|---|
| 1a19a7a91e | [Model name in tall composers, goal controls at the top](./2026-12-25-android-b32-l1-multiline-composer-model-name.md) |

## Done while joining it

Kotlin's `toList()` and `toSet()` read the size of a collection first. When it is one, they take that element without asking whether it is still
there. On a `ConcurrentHashMap` they throw when another thread removes the last entry in between. The lane saw this in `LiveGoatCoreClientReconnect.kt`
when the only machine was removed.

- `copyWhileShared()` in `core/ConcurrentCopies.kt` walks the collection instead. 31133b6726 uses it in the reconnect code and in every other place found with
  the same copy: sockets, open threads, waiting pages, terminals, git runners, shares and mentions.
- The review found two more, in the board of a thread. They are fixed in 69b65b8bf9.
- `Beta32SharedCollectionCopyTest` runs the keepalive job and the reload of a board while the last entry goes. Both tests failed with `toList()`.

## What stays shut

`GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED` is `false`. Gmail, Calendar, Drive, Docs, Sheets and Slides cannot be connected.

## Review

Independent review (claude-opus-5-6, high, two rounds, reading only): PASS. Round one read f706a13d2e, which no review had read, 31133b6726, and the joined
code 3cf5ebd1fd..31133b6726. It found no P0 or P1, one P2 (the board) and four P3. Round two read 69b65b8bf9 and found no P0, P1 or P2.

- Open (P3): a tall composer sets no smallest width for the model name. In a very narrow place next to an effort, about one letter of the name is left.
- Open (P3): TalkBack reads the model button in English in seven of the nine languages. It is older than this branch.

## Proofs (observed 2026-12-25)

JDK 17, stub bindings, on 69b65b8bf9, one variant after the other:

| Variant | Unit | Compose | Failed | Skipped |
|---|---|---|---|---|
| preview | 5,334 | 733 | 0 | 25 |
| dev | 5,334 | 731 | 0 | 25 |
| production | 5,334 | 731 | 0 | 25 |

- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- `Beta32ComposerModelNameTest` and `Beta32GoalControlsTest` write the composers and the Progress sheet in Light and Dark while `AND_B31_RENDER_DIR` is set.
- `crates/goat2-client-core`, `crates/goat2-client-ffi`, `crates/goat2-contracts` and `crates/goat2-bot-face` changed on `goat2` after Beta .31, so the four Rust
  libraries and the Kotlin bindings are built anew.

## Release

The signed APKs and the production bundle are built from the head of this branch. The tag, the version code, the checksums and the checks are in the notes of
`goat2-native-android-v0.1.0-beta.20261225.32`.

No `google-services.json` is on the build computer, so the release has no push.

NOT RUN: any start on a device or emulator, the update from Beta .31, pairing, a goal paused or resumed on a live computer, TalkBack, an upload to Google Play,
`ci:mobile` (the coordinator asked for no `ci:*` label, although the repository's rules ask for it), a check of the new sentences by native speakers, and the
full JVM suites with the real Rust library. The screenshots are headless renders.
