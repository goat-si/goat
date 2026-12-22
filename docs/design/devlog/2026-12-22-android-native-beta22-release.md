# Android native Beta .22: ten slices, Wave 22-R and the release

Branch `pr/android-native-beta22`, based on `goat2`. It joins the ten leaf branches `goat2_android_b22_a1` to `a10`, then the
Wave 22-R Rust client (#7043, c5f407bb0c), and ships `goat2-native-android-v0.1.0-beta.20261222.22`. Screenshots are in
the pull request, #7048.

## Leaf branches

| Slice | Commit | Content |
|---|---|---|
| a1 | a659406cab | Ghostty terminal and the New Terminal picker |
| a2 | c909925407 | Bots home, chat and outbox, Notes |
| a3 | 664c128f36 | Live Voice |
| a4 | 97bc226fac | Settings, fleet and pairing |
| a5 | 3ada3a022d | Steer, sync, branches, Check, Resend and Discard |
| a6 | d6bdedb2a0 | Tables, text size, tool cards |
| a7 | 5faed15442 | Thread list, groups and update pacing |
| a8 | 71193aa794 | New Task, Board plan editor, Diff, Files |
| a9 | c0ed5465fd | Reconnect after a host restart |
| a10 | fcd68a9393 | Image decoding and gallery |

## Decisions

- The composer row has no context ring (owner, 2026-12-22). The ring stays in `/status`.
- Drafts are saved from the start of the app. A picked file is copied to private storage first, because its permission ends with
  the process. A message the outbox accepted leaves the saved draft. Backups exclude drafts.
- User messages hide the capability block a host adds for `@Browser`, `@Computer` and `@Phone`, following
  `apps/web/src/composer/composerCapabilityContext.ts`. The composer, both edit fields, Copy and search show the name only, and a
  mention is edited as one piece.
- `set_hold_uncertain_outbox_messages(true)` runs on every start. A message nobody confirmed waits for the person, in bot chats too.
  Check, Resend and Discard use the existing calls: a held message is not sent while a check runs, and cancel does what discard does.
  Resend falls back to `resend_uncertain_outbox_entry`, because `retry_failed_outbox_entry` accepts only failed entries.
- After a cache clear every computer sends its whole card list again (`LiveGoatCoreClientCardRestart`). While a computer changes its
  subscription, the end of the old list is ignored. The old id is not refused for good, because an offline computer may return under it.
- Clearing all caches also forgets the Pen direct addresses, which `clear_all_caches` leaves to the app. Android saves no favicons.

## Found on the way

- A message held under a Hub disappeared from its thread once the paired computer was reachable directly, because loading a thread
  listed only the messages of the current connection. Resend also went to the wrong computer. Both blocked the thread without a
  working button. Found by review. `loadingTheThreadKeepsAMessageHeldUnderAnotherComputer` fails without the first fix.
- `projectOutboxItems` also converts node ids to environment ids now. In the current host code both are the same value, so this
  changes nothing for real data.
- A thread stopped updating after another page (terminal, files) covered it, until the app was started again. Sent messages reached the
  host but never showed. The page keeps its state and gives up its subscription, and the call that should subscribe again stops at
  `CutoverGatedGoatCoreClient`, which hands out one flow for each thread. `setActiveThreadPresence` now gives back exactly what
  `clearActiveThreadPresence` took. A first version also subscribed bots behind a Hub a second time, which review caught. Found on the
  emulator. `aThreadThatWasCoveredByAnotherPageGoesOnUpdating` and `aBotChatThatWasCoveredKeepsItsOwnSubscriptionAndPages` cover it.
- That first fix could still leave a thread stale when the page was covered or shown again while its computer was offline.
  `subscribeForScreen` now records the threads a screen shows before it looks at the connection. Found by review.
- `LiveTF3AndroidGoatBotParityTest` failed in CI because it gave a background image decode only 0.3 seconds. It now waits up to 10
  seconds and stops as soon as the image shows. With an image that takes 1 second the old test fails and the new one passes.
- `Beta18LiveVoiceV2Test` failed in CI because its fake server took the first frame for the pong. The pong comes from another thread
  than the audio, so either can be first. The server now takes them in any order. With a late ping the old test fails on the same line
  as in CI and the new one passes.
- A cold compile of the three debug variants ran out of memory at the 4 GB that `native-android.yml` gave the Kotlin compiler. It
  passes at 6 GB, the value in `gradle.properties`. The job limit is now 75 minutes. The terminal library
  is built there too, and all three test variants need more than 50 minutes on that runner.
- The build picks the Rust bindings as soon as `generated/` holds them. `-PgoatPenRsBindingsDir` with a missing folder gives the
  build CI uses. Both have to pass.

## Proofs (observed 2026-12-22, code of 336e49edc6)

- With the generated bindings: preview 3,715 unit and 495 Compose tests, production 3,715 unit and 493 Compose tests. 0 failed, 13 unit
  tests skipped in each variant.
- The tasks CI runs, without the bindings: the same counts, and dev with 3,715 unit and 493 Compose tests. 0 failed.
- Independent review: round 1 passed on cddf5e35aa. The final review failed on 83cc16d253 and ba36a1656b (held messages), passed on
  336e49edc6, failed on a93bcb50fb and 5416ee34df (threads that stop updating) and passed on 2cb6ae97ca.
- On 2cb6ae97ca with the generated bindings: preview 3,718 unit and 495 Compose tests, production 3,718 unit and 493 Compose tests.
  0 failed, 13 unit tests skipped in each variant.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- The four Rust libraries are aligned for 16 KB pages.

## Release

The release was published on 2026-12-22 16:14 UTC, before #7048 was merged and before its CI finished. The coordinator asked for this
order because GitHub's shared runners were congested. The APKs are built from 2cb6ae97ca. Later commits in #7048 change only two
tests, the CI time limit and this file.

- Version `0.1.0-beta.20261222.22`, version code 29965905, the same signing key as Beta .21.
- The APKs pass `zipalign -c -P 16`, and every native library in them is aligned for 16 KB pages.
- All 12 native functions of the terminal library are still present in the shrunk code of each APK.
- The files were downloaded again after publishing and are identical to the local builds.
- There is no `google_app_id` in the APKs, and the build uses the stub token provider. Push notifications do not work in this build.

```
957ce0f350fb6be2bf23557b4ce9d6b0a60ac1599dc32e542d0ae2c7f05e9e1c  goat2-native-android-beta-20261222.22-arm64-v8a.apk
0a2ab94cfff5aa76e4b85e864e7208651e41a2418fd8a040df0ab455b4d94be5  goat2-native-android-beta-20261222.22-armeabi-v7a.apk
32602571126a9e2ab16b4e0cfa368f0a6511064fcdd687094cbed84a3a0bee8c  goat2-native-android-beta-20261222.22-x86_64.apk
c092303385e5a7c830025415de71cdcb28d171330625b5c77f98cda50eae9028  goat2-native-android-beta-20261222.22-x86.apk
```

Emulator (Android 15), signed x86_64 APK: it updated Beta .21 and started without a crash.

Emulator, debug builds of this branch paired to a scratch host: mentions, the native terminal, new messages after visiting the terminal
and files, reconnecting after a host restart, clearing caches, and the call pill above the Bot Home sheet.

Emulator, release build of the Dev variant from this code, paired to a scratch host after publishing (owner approved the emulator run):
pairing, typing in the terminal, the Steer badge in a running Codex turn, and a full tool screenshot. No crash. It has the same code and
shrinking rules as the published APKs. The published APKs cannot pair with a scratch host, because a Dev node and a release app use
different protocol names on purpose (`pen/internal/state/names.go`, `Proto`).

NOT RUN: pairing the published APKs with a computer, a real voice call, real channel accounts, a physical phone.

## Open

- While a message waits in the queue of a running turn, the thread shows it twice: the host's copy and the outbox row. It is sent once.
  `suppressEchoedOutboxItems` leaves queued messages out on purpose. Not checked in Beta .21.
- A thread behind a Hub can be subscribed twice after a reconnect, or when a bot chat is also opened as a thread. Streamed text then
  shows twice until the reply is finished. The reconnect case existed before this branch.
- After a restart of the app a thread row shows its project and its folder, also when both have the same name.
- No unit test covers turning the hold on, the Resend fallback, the calls from the runtime into the card restart, or the image fields
  `source`, `state` and `viewedImagePath`. The adapters need the native library.
- The app keeps those three image fields, but no screen reads them yet.
- A thread opened offline without a saved copy shows its waiting messages only after the computer connects.
- Resend goes only through the computer the message was first sent through, so it waits while that one is offline.
