# Android native Beta .24: eight lanes, the Rust client of #7061 and #7062, and the release

Branch `pr/android-native-beta24`, based on `goat2` at c11c65af33.

## Branches

| Lane | Commit | Content |
|---|---|---|
| SlowNet | e04e60fa0c | A thread opens at once on a slow connection |
| A1 | 8ac97614e7 | New Task follows the defaults of the project and the computer |
| A2 | 946bbcce3c | Thread list settings, Inbox, actions on remote threads |
| A3 and A6 | f334cfb426 | Issues, checks, runs, deployments, large and HEIC photos, shares |
| A4 | 3e85b4801a | Thread feed, plan cards, inherited history of a fork |
| A5 | b3880871f7 | Model options, approvals, reading aloud |
| A7 | d52c84229d | Bot settings and connectors |
| A8 | fa903f09ee | Push builds, Notes, removed phones, rotation, rewind on another computer |

Each lane has its own entry, `2026-12-22-android-b24-*.md`.

**How the history was joined.** `goat2` holds Beta .23 (#7071) as one squashed commit, and the lanes carry its original commits.
Merging e88ae92503 with the parent of #7071 gives the tree of #7071, except for the later shared file fix, which `goat2` has. So
46da817da7 records e88ae92503 as merged and keeps the content of `goat2`. The eight lanes then merged without conflicts.

## Joined between the lanes

- **A7 and A8, connector sign-in.** `MainActivity.deliverLink` offers a returning link to `ConnectorOAuthReturns` first. Before that, a
  cancelled or failed sign-in was not reported.
- **SlowNet and A4, a plan on a saved page.** SlowNet holds approvals until the computer confirms a saved page. The plan card did not know
  that, and an outdated plan could be approved. It has no buttons now until the page is confirmed.
- **A2 and A7, "Show GOAT Bot threads".** A7 writes both keys and A2 reads both. One test now drives the real settings service and the real
  list store together.
- **A5 and A8, reading aloud.** The manifest names the text-to-speech service that A5 needs.

## In step with the Rust client

The lanes were built with stub bindings, so none of them could see these two.

- **#7061.** `FfiRemoteCommandGateFlags` has a new field with a default. The Kotlin mappers compiled without it and dropped it in both
  directions. Rewinds on another computer still worked, because Kotlin decides those frames itself. Kotlin keeps doing that:
  Rust would let `checkpoint_redo` through, which a phone may never send.
- **#7062.** `client_pong` was missing from the list of known host frames. No phone sends `client_ping` yet.

`Beta24IntegrationWiringTest` reads the Rust sources and compares the gate flags, the host frames and the branching frames with the Kotlin
copies. The build also asks for the #7061 export, so older bindings are named as missing with `-PgoatRequireNativeFfi=true`.

## Found by the contact sheets

`contactSheetPreviewDebug` is not part of CI and had not passed for several releases. On untouched `goat2` 30 of its 92 classes failed and 4
never ended. It was not a lack of memory.

- **Classes that never ended.** An endless animation asked for its next frame at once, so `idle()` never returned. The two test drivers
  now give one frame per 16 ms.
- **A bot's old picture stayed** (app fault, since Beta .6). `BotRosterAvatar` kept its state when the picture was removed or replaced.
- **Removing an attachment looked possible while a new task was being sent** (app fault). A tap did nothing, but a screen reader announced
  the button as available.
- **`/plan`.** One class expected it. A5 took it away on purpose, because hosts refuse Plan.
- **Old expectations.** The rest expected an older interface, such as the Threads tab at the start or old labels. 86 of the 92 classes pass
  now, against 58 on `goat2`. The changes are in test files only.
- **Six classes still fail**, as they do on `goat2`: `DemoContactSheetTest`, `RichContentEvidenceTest`, `ThreadScreenEvidenceTest`,
  `ThreadsRenderTest`, `ThreadsRosterAndEmptyRenderTest` and `WorkspaceNavigationRobolectricTest`. A first repair made some of them pass by
  dropping checks, so it was not taken.
- Two more suspected app faults were looked at in the demo app on `goat-dev` and are none. The project filter is still there after the app
  was stopped and started, and the pull request list shows its rows.

## Review

Independent review (Claude Sonnet 5.6, high), two rounds. Round 1 of 0c082626a5: FAIL, one P1, a test that only the preview
variant could pass. Round 2 of 88219ba7d4: PASS, no P0, P1 or P2. It also covered the three lane fixes nobody had reviewed: de59f043c7,
bb09d751e8 and bd4cb1c28c. It read the code and ran nothing. The two app fixes found by the contact sheets came after it.
The two app fixes were checked with the contact sheet tests that found them. No independent reviewer read them.

## Proofs (observed 2026-12-23)

- JDK 17, the tasks CI runs, with stub bindings: preview 3,997 unit and 658 Compose tests, dev and production 3,997 and 656. 0 failed, 13 unit
  tests and 1 Compose test skipped in each. Preview and dev ran on d540c295d5, production on c234938394. Only tests and documents changed
  between them.
- `anOpenNotesPageAppearsWhenTheComputerAnnouncesNotesAfterwards` failed once in production. The Notes page asks the phone's storage in the
  background, and the test gave it three frames. Under CPU load the old test failed 14 of 50 runs. With a bounded wait, the class passed 50
  of 50. A second Notes test had the same weakness and got the same change.
- Failed before the fix, pass now: the connector sign-in, the gate flags, the host frames and the plan on a saved page.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.

## Release

`goat2-native-android-v0.1.0-beta.20261223.24`, published on 2026-12-23 01:01 UTC, before the pull request was opened, as the coordinator asked.
Built from c234938394, version code 29966456, the same signing key as Beta .23.

| APK | Beta .23 | Beta .24 | Rust library before | Rust library now |
|---|---|---|---|---|
| arm64-v8a | 53.3 MB | 53.6 MB (+0.5%) | 34.55 MB | 34.58 MB |
| armeabi-v7a | 42.6 MB | 42.8 MB (+0.6%) | 23.84 MB | 23.86 MB |
| x86_64 | 59.2 MB | 59.4 MB (+0.5%) | 40.33 MB | 40.35 MB |
| x86 | 62.6 MB | 62.9 MB (+0.5%) | 43.91 MB | 43.94 MB |

- The release was built with the real bindings and `-PgoatRequireNativeFfi=true`, which checks that they and the library are there.
- APKs and libraries are aligned for 16 KB pages, and each APK has all 12 functions of the terminal library.
- The files were downloaded again after publishing and match the local builds.
- On `goat-dev` (Android 15) the x86_64 APK updated Beta .23, started cold and opened every tab through Phone Use. No crash.
- AS-01 stays open. No `google-services.json` was found on the build machine, so this build has no push. It was built with
  `-PgoatAllowReleaseWithoutPush=true`, and the release notes say so.

NOT RUN: pairing the signed APKs with a computer, a throttled network, a real voice call, real connector accounts, a physical phone, and the
full unit suites with the real bindings.

## Open

- The limits each lane lists in its own entry.
- From the review, P3: a tap on "Load earlier" while the rest of the page loads in the background does nothing.
- The six contact sheet classes above. `contactSheetPreviewDebug` is not part of CI, so it can fall behind again.
