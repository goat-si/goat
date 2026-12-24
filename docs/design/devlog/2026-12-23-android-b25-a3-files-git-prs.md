# Android Beta .25 lane A3: files, Git, issues, pull requests, Media Studio

- Lane: `AND-B25-A3`, branch `goat2_android_b25_a3_files_git_prs`, base `a609bec603`.
- Scope: `D4-NEW-02`, `-03`, `-12`, `-16`, `-19`, `-20`, `-21`, `-34`, `DV-02`, `-05`, `-08`, `-12`, `-13`, `RP-09`, `RP-10`, `NQ-05`,
  and the in-app link audit `A-05`, `A-06`, `A-07`, `A-21`, `A-22`.

## What changed

| Finding | Change |
|---|---|
| D4-NEW-02 | A head goes only with `merge`, only without a merge queue, and only for a method the provider lists in `expectedHeadMergeMethods` (`mergeHeadSha`). |
| D4-NEW-03 | `FleetRoutedMediaHostCalls` refuses every change for a relayed computer before it is sent. Reads and new images from text still go through. The studio says so and hides the provider sheet, references, edit, video, save and delete. The routing also runs with the client the app really uses (`HotShellOverlayGoatCoreClient`), which the older class check left out, so reads failed there. |
| DV-02 | Text files are edited in place and saved with `workspace_write_file` and the version that was read. A changed or deleted file asks first. Files whose format would be lost, files over 200,000 characters, partly loaded files and files outside the workspace stay read-only. Unsaved text comes back when the file is opened again while the app runs. It does not survive the end of the app process. |
| DV-12, DV-13 | Find in file and go to line, over the whole loaded text. |
| D4-NEW-16 | A `binary_file` refusal fetches the bytes and offers Open and Share. |
| A-07 | A full path keeps its leading slash. Inside the workspace it becomes a workspace path. |
| D4-NEW-12, A-06, D4-NEW-34, DV-05 | Issue text is Markdown, issues open in the browser, and a new issue takes labels and assignees. |
| DV-08 | Remote branches have their own section, and the search asks the computer. |
| RP-09 | A repository without a remote can be published to GitHub. An unfinished publish resumes with the same request. |
| RP-10 | A new pull request takes title, description, base and draft state. Empty text is written by the computer. |
| D4-NEW-19 | Git writes wait 120 s. Reads keep 15 s. |
| D4-NEW-20 | Thread diffs have syntax colours and mark the changed words. |
| D4-NEW-21 | The pull request detail, changed files, activity, discussion and guide are in nine languages. The full diff screen and the edit, review and reviewer sheets are still English. |
| NQ-05 | Review comment photos over 10 MB, and HEIC photos, become JPEG. Animations are not converted. |
| A-05, A-21 | Pull request and issue links in descriptions, comments and guides open in the app, on the host of the project. `/files`, `/commits`, `/checks`, `#discussion_r` and `#issuecomment-` go to their place. |
| A-22 | Images and videos of a description open in the app. One that cannot be loaded goes to the browser. |

## Decisions

- **Pull request copy is looked up by its English sentence** (`PullRequestTranslator`, arrays `b25_pr_source` and `b25_pr_text`). The logic files keep
  the sentences they share with React Native, and their tests stay as they are. Messages that may come from the computer are only matched as whole phrases. Many phrases reuse existing GOAT translations. The others
  were written for this lane and have had no native speaker review.
- **The host of a pull request comes from its project** when the route has none (`ForgeLinks.hostOf`). `GoatRoute.PullRequest` belongs to lane A2.
  When it gains `host` and `navigationUrl`, `PullRequestTarget.of` passes the host and `PullRequestAnchorRequests.offer` takes the address.
- A link to one file or line of a diff opens the changed files, without scrolling to that file.
- Attachments of private repositories need a signed-in browser, so they fall back to it.

## Verification

- Red first: the route tests in `Beta25FilesGitPrsMediaTest` use only names that the base also has. On the sources of `a609bec603`,
  24 of them and the updated `Beta23PrPerfSettingsTest.everyActionFollowsTheComputersHeadRule` fail. The two that pass there are controls.
  `d4new19` fails there on the missing form before it reaches the timeout.
- `Beta25FilesGitPrsPartsTest` tests parts that do not exist on the base, so it has no red run. Tests added after round 1 were not run on the base either.
- `node scripts/check-native-mobile-ratchets.ts`: 0 / 0. `node scripts/check-discipline.ts`: 0 findings.
- C-Gate round 1 (Sonnet 5.6, high) on `20f0b90658`: FAIL. P1: the studio routing never ran with the client of the app. P2: unsaved text lost on
  navigation, four timeline phrases left in English, messages of the computer rewritten by short patterns. All four are fixed, with tests.
- C-Gate round 2 (Sonnet 5.6, high) on `bbaa27e658`: PASS, no P0 or P1. Its four P3 findings are fixed in `d36b15ad6a`, which no reviewer has read.
- Full previewDebug suite on `d36b15ad6a`: 658 Compose tests (1 skipped) and 4,041 unit tests (13 skipped), 0 failures.
- The changed screens were rendered headless and looked at. No images are committed.
- NOT RUN: emulator, live computer, signed APK, `scripts/check-ratchets.ts` (needs `node_modules`, no TypeScript changed).
