# Android Beta .33: eight lanes, reports of AI output that reach GOAT, and the release

Branch `pr/android-native-beta33`, based on `goat2` at e1b432fe3f. The lanes started from 039284051d.

## Branch

| Head | Lane |
|---|---|
| a228ef337f | [Unmute in Live Voice, tabs that stay down on rotation](./2026-12-25-android-b33-l1-voice-unmute-dock-rotation.md) |
| b8d6ce5463 | [Text selection in place, the model button in nine languages](./2026-12-25-android-b33-l2-inline-selection-and-composer-l10n.md) |
| 36d5ba07e7 | [Bot chat scrolling and history as on iOS](./2026-12-25-android-b33-l3-bot-scroll-history-parity.md) |
| a7d84706e0 | [Pairing and what Google Play refuses](./2026-12-25-android-b33-l4-pairing-play-blockers.md) |
| 7beaa31eae | [Languages, drafts, demo mode](./2026-12-25-android-b33-l5-l10n-drafts-parity-demo.md) |
| 791c57d9c3 | [Push, Media Studio, Hub, settings, vault, forms](./2026-12-25-android-b33-l6-prelaunch-audit-p1s.md) |
| b3bac77272 | [Folder browser and start folder](./2026-12-25-android-b33-l7-folder-browser.md) |
| a9d52cf80d | [Fast recovery on 5G](./2026-12-25-android-b33-l8-fast-5g-recovery.md) |

## Decisions while joining them

- **The effort is translated once.** `effortLevelText` (L5) knows every level, so `spokenEffort` (L2), which knew three, is gone.
- **Transfers** (`LivePenHttp.kt`): downloads end with their connection (L8). The three Media Studio jobs keep their 300 s (L6), keep their result when
  the connection was replaced meanwhile, and do not count as an upload.
- **Older messages of a bot chat** that did not load (L3) stay marked during a reload nobody asked for (L8), until that reload worked.
- **A gap in a thread** that cannot be read (L3) no longer starts the automatic retry (L8). The newest page arrived each time and reset the count, so the
  two together asked 300 times in ten minutes. A refresh, a new connection or coming back to the app reads it again.
- **A test of L3** looks at message 5 instead of 12. The menu of L2 makes a row 89.5 dp tall, so nine fit on the screen.

## Reports of AI output

`AiOutputReport.kt` posts to `https://auth.trygoat.ai/v1/reports` with the fields of the iOS lane: category, note, provider, app version, language, platform and
a random id. The sheet never gets the response, so it cannot send it. Keys in the note are masked on the phone. Only 200 or 201 with a report id
counts as sent. The same words sent again keep their id, and the server stores them once. A report that was not sent can go by email to the
support address, or be copied when there is no mail app. The provider is its kind ("Claude"), never the name of an account.

## First connection

"Get GOAT for your computer" stands beside "Explore demo". It opens `https://trygoat.ai/download/?os=mac`. Without the query the page offers an Android phone
an APK of the app, which an app from Google Play should not lead to. The empty list of projects says "Connect computer" and "Change computer".

## Review

Independent review (claude-opus-5-6, high, two rounds, reading only). Round one read 016bd00507: one P1 (the download link), three P2 and three P3. All were
fixed except one P3. Round two read ccebe25c8b: PASS, no P0, P1 or P2, two P3.

## Open

- P3: the download page still lists the APK further down. A view of the page for people who come from the app would fix it.
- P3: a Media Studio job that is running while the computer is renamed or gets new addresses shows as failed. Compare only the id and key of the computer.
- P3: a report names the provider that is chosen now. After a switch of the model that is not the one that wrote an older reply. iOS does the same.
- "Hub" is still in the empty states of Threads, Notes and the wide layout, and on the page of connections.
- The gaps the lanes list in their own entries.

## Proofs (observed 2026-12-25)

JDK 17, stub bindings, on f425c93eb9, one variant after the other:

| Variant | Unit | Compose | Failed | Skipped |
|---|---|---|---|---|
| preview | 5,677 | 727 | 0 | 26 |
| dev | 5,677 | 725 | 0 | 26 |
| production | 5,677 | 725 | 0 | 26 |

- The first full runs did not end. The unit tests share one JVM, and three lanes brought a Robolectric sandbox each (28 to 31), every one with its own
  copy of the app's classes. At 2 GB the JVM only collected garbage, and `Beta25ActiveTurnReentryTest.r19`, which waits in real time, failed. With 5 GB
  the same code passed in under six minutes. f425c93eb9 gives that JVM 3 GB. It changes no app code after the reviewed ccebe25c8b.
- The tests for the gap, the Media Studio job, the download link and a report tapped twice failed before their fixes.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- The four Rust libraries and the Kotlin bindings were built anew. `link-state.cjs status android`: ready, no problem.
- `Beta33DemoModeTest` and `Beta33IntegrationTest` draw the first connection and the report in Light and Dark while `AND_B31_RENDER_DIR` is set.

## Release

The signed APKs and the production bundle are built from the head of this branch. The tag, the version code, the checksums and the checks are in the notes of
`goat2-native-android-v0.1.0-beta.20261225.33`. The build of the production bundle reads `google-services.json` from outside the repository, so that bundle
has push. The Beta APKs have none.

NOT RUN: any start on a device or emulator, the update from Beta .32, pairing, a real 5G connection that dies, a real report to the server (only refused
requests were sent to it), a push to a phone, TalkBack, an upload to Google Play, `ci:mobile` (the coordinator asked for no `ci:*` label, although the
repository's rules ask for it), a check of the new sentences by native speakers, and the full JVM suites with the real Rust library. The screenshots are
headless renders.

## After the release: goat2 merged in

The release is built from acdac9867e. While its checks ran, `goat2` moved to 8d09bebbef, and #7363 and #7364 conflicted with this branch.

- #7363 moved the fallback supervisor out of the app and the draft models to a file of their own. The changes of L8 and L5 moved along.
- #7364 chose one Korean word per thing. "Connect computer" is "기기 연결" now, and "Change computer" is "기기 변경". `KoreanOneWordTest` passes on the new texts.
- #7363 stopped exporting 202 Rust functions. The app compiles against bindings generated from the merged tree, so no lane calls one of them.
- The numbers of the full suites on the merged tree are in the pull request.

## What stays shut

`GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED` is `false`. Gmail, Calendar, Drive, Docs, Sheets and Slides cannot be connected.
