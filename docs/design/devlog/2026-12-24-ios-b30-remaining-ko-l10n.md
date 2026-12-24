# iOS Build 30 L1: the remaining screens follow the app's language

## Goal

A Korean check of Build 29 still found English on Library > Memory, Settings > Account, the thread toolbar, Files, Diff, Artifacts,
new threads, scheduled tasks and Usage. This slice, on `goat2_ios_b30_l1_remaining_ko_l10n` from `2634dfb309`, puts them into
all nine languages (en, ko, ja, zh-Hans, de, es, fr, pt-BR, ru).

## What changed

- **Library.** Memory list and reader, bot files, bot notes, archived threads, empty and offline states, search fields.
- **Settings > Memory.** All tabs, the editor, permanent forget and restore, and the messages of the view models behind them.
- **Account.** Web sessions, paired devices, the plan and recovery cards, "Sign in with Apple".
- **Threads.** Row ages ("369d" is "369일"), snooze times, pull request ages, "GOAT, Threads" for VoiceOver, the toolbar and its Git,
  Terminal and thread menus.
- **Composer and feed.** "Ask anything" in an open thread (seen in English on an iPhone with Build 29), the two decline placeholders,
  the send and attachment menus, the bar for a queued message, the empty thread and the rows for earlier messages.
- **Files, Diff, Artifacts.** The browsers, the file screen, the review screen and the artifact viewer with its sheets.
- **New thread.** Draft, project, branch and environment screens, and the alerts for sending.
- **Scheduled tasks and Usage.** Editor, list, intervals, next run times, reset credits, limits, tokens and charts.

## Decisions

- New texts use `GoatL10n.sourceText`, as in Build 29. Counts of one and many are separate entries.
- Constants that held a text are computed now. A stored one would keep the language of its first use, and a test looks for them.
- Percentages are passed with their sign ("%1$@ left"), because a bare "%" fails the format checks of the catalog.
- "a PR" keeps its article in English only. The other languages get "PR".
- The shared Rust core writes the reset countdown in English, so the other languages use the Swift formatter.
- Six words need another translation than the same English elsewhere and have keys of their own, for example `usage_cost_input`:
  the existing "Input" is the answer a thread waits for.
- Memory texts reuse the wording of the existing `settings_*` entries with the same English. German says "Gedächtnis".
- Texts that were Korean or English in the code now come from the catalog. The Korean is the same except where the catalog already had
  an entry for the same English, for example "Not bound", which now reads "연결 안 됨".

## Verification

- Catalog: 2,887 entries at the base, 3,871 now. None dropped, none changed, none empty in any of the nine languages.
- `swift build --build-tests`: exit 0, 0 warnings.
- `swift test` without the three tests below: 6543 XCTest tests with 89 skipped and 0 failures, and 878 Swift Testing tests passed.
- Two runs before the last one had one failure each while the load average was 17 to 27, in tests this slice does not touch:
  `testP0_3_LiveClientAndMemoryHandlerDeallocateCleanlyAfterSoakBursts` (3 of 10 runs of its class failed too) and
  `testStalledBotHydrationRPCDoesNotBlockWorkspaceSnapshotBeyondGraceWindow`. At a load of about 12 both passed 20 of 20, here and
  at the base. The last full run, on `e9d87a21dc`, had no failure.
- `xcodebuild` Debug for the Simulator: succeeded, 0 warnings. Native ratchets and `check-discipline`: 0 findings.
  The largest changed production file has 752 lines.
- Independent review (Opus 5.6, high), round 1 on `8b93e9e004`: one P1 (token input was labelled "answer" in es, fr, pt-BR and ru),
  seven P2 and six P3. The P1, the P2 and four of the P3 are fixed. The other two are the terms and the decision history under Open.
- Round 2 on `b9cd54ff1a`: PASS with 0 P0/P1, one P2 (one more stored constant, which the test did not see) and four P3. All five
  are fixed after it, and those last edits had no further review.
- Phone Use on the shared iPhone Simulator, iOS 27.3, Korean, preview data: Library > Memory, the Threads header, the thread toolbar
  labels, the composer placeholder, the attachment menu and the empty thread.

## Open

- The older memory page for computers without the new memory (`SettingsMemoryLegacy*`, import, sharing and sync diagnostics) is still English.
- The composer still has English in the model and reasoning picker, dictation, and the descriptions of slash commands and mentions.
  Work-log words such as "Read file" are English too, as are VoiceOver labels such as "Start live voice" and "View 3 devices".
- The history of decisions (states, roles, title and empty states) is English.
- French and Brazilian Portuguese call the tab "Conversations" and "Conversas", while most texts say "thread".
- Still partly English: adding a project, media previews, comments in the diff and webhook deliveries.
- Dates in a few lines follow the language of the phone, not the language chosen in the app.
- "Comment on Line 5" is translated around the line label, which stays English because the same label is sent to the agent.

## Not run

- NOT RUN: `testALinkInAQuestionOpensItsThread`, `testALinkInADecisionOpensItsThread` and
  `testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn`. They hang on this Mac (AppKit mouse-up).
- NOT RUN: the other changed screens on a Simulator, and any screen in the seven languages other than English and Korean.
- NOT RUN: a paired host, a physical iPhone, CI, and a check by native speakers.
