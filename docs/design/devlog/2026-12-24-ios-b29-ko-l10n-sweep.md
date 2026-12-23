# iOS Build 29 L2: the most-seen screens follow the app's language

## Goal

Korean readers saw English on the core screens of Build 28. This slice, on `goat2_ios_b29_l2_ko_l10n` from `bba27b6504`, puts
those screens into all nine languages (en, ko, ja, zh-Hans, de, es, fr, pt-BR, ru) and stops a leaking work-log animation.

## What changed

- **Pull requests.** Filter chips, menus, saved views, search fields, empty and offline states, and row labels.
- **Threads.** Row menu, swipe actions, snooze, dialogs, message actions and queued messages.
- **Inbox.** Request types, answers, delivery states. `InboxWireWords` translates the approval and handoff words a computer sends.
  Only the shown label changes, the decision sent back is the same.
- **Settings > Machines.** The section that picks the default computer is headed "Default computer" / "기본 컴퓨터". It showed the
  computer's name before.
- **Pairing.** The title is "Pair a computer" without a paired computer and "Pair another computer" with one or more. A note above the
  scanner says that prompts and shared files go to the AI provider configured on the paired computer (Guideline 5.1.2(i)). The
  account card and its approval and sign-in texts are translated too.
- **Account.** The whole deletion page, and the unbind and sign-out prompts. The typed phrase stays `DELETE ACCOUNT`, because the
  computer checks it.
- **Work-log sweep.** `ThreadShimmerLabel` sweeps only while its tab is open and the label is on screen. It stops with a zero-length
  animation, as `GoatBotActiveWorkPill` does.

## Decisions

- New texts use `GoatL10n.sourceText`, whose catalog key is the English text with the prefix `source:`.
- `pr_status_open` holds the verb (열기, Öffnen) in the translations. Existing entries were not to change, so the state word has its
  own entry, `pr_state_open`. The old entry has no reader left.
- Source text says "computer" where it said "machine" in the pairing titles. Older tests with the exact words were updated.

## Verification

- Catalog: 2,167 entries at the base, 2,887 now. None dropped, none changed, none empty in any of the nine languages.
- `swift build --build-tests`: exit 0, 0 warnings. `xcodebuild` Debug for the Simulator: succeeded, 0 warnings.
- `swift test` without the three tests below: 6433 XCTest tests with 88 skipped and 0 failures, and 871 Swift Testing tests passed.
- An earlier run had three failures while the load average of the Mac was as high as 78.
  `ComposerSecretScannerTests testTimeGrowsWithTheTextOnly` then passed 10 of 10 alone, and `SettingsProviderDraftRaceTests` passed
  in the next two full runs. The third is the race below.
- Native ratchets and `check-discipline`: 0 findings. The largest changed production file has 795 lines.
- Two independent reviews (Opus 5.6, high): both PASS with 0 P0/P1. Round 2 read `459f471a52`. Its P2 and its wording findings were
  fixed after it, as was `pr_state_open`, and those last edits had no further review.
- One of those edits (`3efa3b027f`) changed the de, fr and pt-BR text of an existing entry, the remote thread deletion message. The
  next commit restored it and gave a thread whose computer has no name its own sentence.
- Phone Use on the shared iPhone Simulator, iOS 27.3, Korean, preview data. On the build of `3efa3b027f`: pull request rows and their
  VoiceOver labels. On earlier builds of the same day: filter chips, account menu, pairing, Inbox, Threads, Machines,
  account deletion and the thread menu.

## Known test race, also at the base

`Wave11ARemoteBrowserTests testLoadFailureRetriesByItselfWhenTheMachineReturns` fails when the late `disconnected` event sets the
browser back to `live` after the failed load. At the base it failed 20 of 20 alone and 6 of 20 with its class, and on this branch 20 of
20 and 5 of 20. `S13aRemoteBrowserSessionTests testFailedLoadDoesNotScheduleTimerRetry` goes through the same code and failed 10 of 10
alone here. It was not run alone at the base. No browser file changed in this slice.

## Open

- The rest of Settings > Account (web sessions, paired devices, account rows) is still partly English.
- `CloudWorkspacesView.swift` belongs to another slice and keeps "Sign in with Apple" and "OK" in English.
- The Threads header is read as "GOAT, Threads" by VoiceOver, and row ages such as "369d" are not translated.
- The sweep tests see the start and stop calls and the source text. They do not measure drawn frames.

## Not run

- NOT RUN: `testALinkInAQuestionOpensItsThread`, `testALinkInADecisionOpensItsThread` and
  `testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn`. They hang on this Mac (AppKit mouse-up).
- NOT RUN: the "Default computer" section on a Simulator, because the preview data has no default to pick. Tests cover its heading.
- NOT RUN: the pairing title with no paired computer on a Simulator. Tests cover it.
- NOT RUN: `S1ShellAccessibilityTests` on iOS. Its expected label was updated, and macOS skips it.
- NOT RUN: the final commit on a Simulator. It was built for it, and differs only in the deletion message.
- NOT RUN: a paired host, a physical iPhone, Dark, frame measurements of the sweep, CI, and a check by native speakers.
- NOT RUN: screens in the seven languages other than English and Korean.
