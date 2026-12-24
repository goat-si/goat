# Android Beta .28: ready for Google Play, more rules in the shared core, and the release

Branch `pr/android-native-beta28`, based on `goat2` at d3b10e6e8c. That base has the 3D bot faces for Android (#7177), the follow-up to them (#7176) and the
four shared-core changes #7168, #7169, #7170 and #7173.

## Branches

The commits were picked one by one, in this order.

| Source commits | Lane |
|---|---|
| e307162ff1..4b3f2964bd, 4 commits | [Google Play rules and the name GOAT2](./2026-12-24-android-b28-store-compliance.md) |
| 08b6e99c7e..d0578e847f, 2 commits | Bot colors, the Bots tab and Connect apps on the shared core (#7168, #7170) |
| 87e285b501..183451d051, 2 commits | Cards between threads, titles and typed bot addresses on the shared core (#7173), and two pairing fixes |
| 7359f054a1..c13880a912, 3 commits | [The Inbox on the shared core](./2026-12-24-android-b28-inbox-core-ffi.md) (#7169) |

The second and third lane have no entry of their own.

One conflict: the list of required functions in `app/build.gradle.kts`. The blocks of #7169 and #7173 are both kept. The functions of #7168 and #7170 were
in no list, so a build against an older library failed without saying which functions are missing. 9417993e98 adds them. All 172 required functions exist in the
bindings of this build.

## What stays shut

`GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED` is `false`. Gmail, Calendar, Drive, Docs, Sheets and Slides cannot be connected.

## Review

Independent review (claude-opus-5-6, high, reading only).

- Round 1 of d3b10e6e8c..f54256557e, the first three lanes: PASS. No P0 or P1, two P2, four P3.
- Round 2 of f54256557e..9417993e98, the Inbox and the list of functions: PASS. No P0 or P1, one P2, two P3.

One P3 is fixed in 9417993e98 (the missing names). The rest is open:

- **P2, an answer for an id that two computers list.** `DirectInboxUniFfi.find` returns nothing for every refusal, also for an ambiguous id. `respondToInboxItem`
  and `answerInboxText` then choose a computer by the id alone. The ids contain the thread id, and a computer should refuse an id it does not know, so this is unlikely.
  The path guessed before this Beta too. Fix: fall back only when the request was not found.
- **P2, reporting an AI answer leaves the app.** It opens a page of trygoat.ai. Google Play can reject the app for that. A form in the app needs a server endpoint.
- **P2, deleting an account without a computer.** The app says that no computer is needed. The page starts with the steps that need one, and the other way is an email.
- P3: `BotRosterCore` and `inboxOpenRequests` do not catch an error of the shared core, which would close the app. No input that causes one was found.
- P3: a Connect apps answer that the core refuses shows signed-out apps as "Not connected". Google stays shut.
- P3: Settings > Account shows no deletion link while a paired computer is offline and the status of the account is unknown.
- P3: two Inbox rows with one item id share a card. A wrong request id is refused when the answer is sent.

## Size of the change

Production Kotlin with the bridge to the shared core, against d3b10e6e8c: 2,815 lines added, 2,241 removed (+574). Two lanes remove more than they add. The typed
bridges and the store rules take that back.

## Proofs (observed 2026-12-24)

- JDK 17 with stub bindings on 9417993e98: preview 5,043 unit and 729 Compose tests, 0 failed, 19 and 1 skipped. The results of the dev and production
  variants are in the pull request. It is not merged before they pass.
- `cargo test -p goat2-client-core -p goat2-client-ffi`: 0 failed. The first run had 8 failures in `cloud_auth_ffi`, because this shell creates folders that a group can
  write to and the vault refuses those. With `umask 022` the crate passes.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.

Three runs before that gave no result. The Kotlin compiler had 2 GB of memory, because `~/.gradle/gradle.properties` of the build computer wins over the 6 GB in the
repository. `-Pkotlin.daemon.jvmargs=-Xmx6g` on the command line wins over both.

## Release

The coordinator asked for the merge first and the release right after it. The tag, the version code, the checksums and the check of the
production bundle are in the notes of `goat2-native-android-v0.1.0-beta.20261224.28`.

No `google-services.json` was on the build computer, so the release has no push (AS-01).

NOT RUN: any start on a device or emulator (`goat-dev` is paused on this computer), the update from Beta .27, pairing, a real account deletion, an answer to a
real request, an upload to Google Play, a check of the new sentences by native speakers, and the full JVM suites with the real Rust library.
The screenshots are headless renders.
