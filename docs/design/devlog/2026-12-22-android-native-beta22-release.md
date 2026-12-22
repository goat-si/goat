# Android native Beta .22: ten slices, Wave 22-R and the release

Branch `pr/android-native-beta22`, based on `goat2`. It joins the ten leaf branches `goat2_android_b22_a1` to `a10`, then the
Wave 22-R Rust client (#7043, c5f407bb0c), and ships `goat2-native-android-v0.1.0-beta.20261222.22`. Emulator results, screenshots
and the release build are in the pull request and the release notes.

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
- A cold compile of the three debug variants ran out of memory at the 4 GB that `native-android.yml` gave the Kotlin compiler. It
  passes at 6 GB, the value in `gradle.properties`. The job limit is now 45 minutes, because the terminal library is built there too.
- The build picks the Rust bindings as soon as `generated/` holds them. `-PgoatPenRsBindingsDir` with a missing folder gives the
  build CI uses. Both have to pass.

## Proofs (observed 2026-12-22, code of 336e49edc6)

- With the generated bindings: preview 3,715 unit and 495 Compose tests, production 3,715 unit and 493 Compose tests. 0 failed, 13 unit
  tests skipped in each variant.
- The tasks CI runs, without the bindings: the same counts, and dev with 3,715 unit and 493 Compose tests. 0 failed.
- Independent review: round 1 passed on cddf5e35aa. The final review failed twice on the held messages above and passed on 336e49edc6.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- The four Rust libraries are aligned for 16 KB pages.

## Open

- After a restart of the app a thread row shows its project and its folder, also when both have the same name.
- No unit test covers turning the hold on, the Resend fallback, the calls from the runtime into the card restart, or the image fields
  `source`, `state` and `viewedImagePath`. The adapters need the native library.
- The app keeps those three image fields, but no screen reads them yet.
- A thread opened offline without a saved copy shows its waiting messages only after the computer connects.
- Resend goes only through the computer the message was first sent through, so it waits while that one is offline.
