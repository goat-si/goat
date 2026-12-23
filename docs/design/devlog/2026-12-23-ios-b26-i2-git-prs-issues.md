# iOS Build 26, lane I2: Git, pull requests and issues

Branch `goat2_ios_b26_i2_git_prs_issues`, based on `goat2` at `2f3c2e15df`. No PR: the coordinator integrates the branch.

## What changed

| Item | Result |
|---|---|
| DV-07 | Re-run all checks, enter and leave the merge queue, dismiss a review with a reason, start a workflow with its inputs. Each action shows only where the host, the viewer and the phone may use it. |
| D4-NEW-09 | Merge sends the head commit that was on screen where the host accepts one for that method. Elsewhere the phone reads the pull request again and stops at a new commit. Auto-merge and merge-queue repositories send none. |
| D4-NEW-10 | The list keeps one cursor per project. A project that fails to load more keeps its cursor. |
| DV-05 | Label and assignee pickers in the issue edit sheet. |
| DV-08 | Remote branches section, search and checkout. |
| RP-09 | Publish to GitHub in the Git sheet when the repository has no remote. |
| RP-10 | Optional title, description, base branch and draft in the Create PR sheet. Empty fields are not sent. |
| D4-NEW-19 | Handoff, branch switch and publish wait 120 seconds. |
| D4-NEW-21 | The pull request detail, its Guide and its discussions use the catalog in 9 languages. |
| I-05, I-06 | Pull request and issue links in descriptions, comments, reviews and guides open in the app. The Issues sheet closes before the pull request opens. |
| I-24, I-26 | A link picks the tab and row it names. Bitbucket pull request links open in the app. |
| Publish from New project | `publish_repository` sends `cwdOnlyIntent` and the signed-in account. The coordinator approved this fix in `Features/Library/LiveGoatCoreClient+Projects.swift`. |

## Decisions

- The host replaces all labels or assignees and takes at most 30. An issue with more keeps them: the pickers stay off, because saving would drop the rest.
- Buttons that say "Open on GitHub" still open the browser. Only links in written text open in the app.
- A linked comment shows even when the saved filter hides it. The saved filter does not change.
- Merge method names (Squash, Rebase) stay as Git terms in every language.
- Older tests that looked for English literals in the source now look for the text key. The Bitbucket link in the "opens in the browser" tests became an Azure DevOps link.

## Review

Round 1 (Claude Sonnet 5.6, high) on `88b9bc1dcd` failed with one P1. The phone named a head commit on every merge, and the host refuses that where `expectedHeadMergeMethods` leaves the method out (Bitbucket, Cursor Origin, GitLab rebase). Fixed with tests that failed first. Also fixed: links in the same project keep their thread, so they open on a peer. A computer that goes offline keeps its place in the list. A failed Create PR keeps the typed text. A cleared required workflow input blocks Run. Four English strings in discussions are translated.

Round 2 on `c7749bcba7` failed with one P1 in that fix. The question about the merge head left out the thread, so a peer refused it and the merge still named the commit. Fixed in `00272b8647` with a peer test that failed first. That commit also ties the kept Create PR text to its branch (P3).

Round 3 (Claude Opus 5.6, high), a short extra round the coordinator approved, covered `c7749bcba7..00272b8647` and passed with no P0 or P1. It was a static review. Two P3 notes stay open:

- If the branch changes while the Create PR form is open and the create then fails, the text is kept under the new branch (`GitOverviewViewModel.swift`).
- If the host returns no head commit for a pull request, the merge goes through without a commit check (`PullRequestDetailViewModel.swift`). It is not known whether any forge does that.

Where the forge cannot compare the commit, a push between the last read and the merge can still slip through. Only the host can close that gap.

## Open points

- New Task switches branches with the 15 second default (`Features/Threads/LiveGoatCoreClient+NewTask.swift`). Lane I5 has it.
- The confirmation for creating a pull request from the default branch does not offer the new fields.
- The New project page cannot create or publish against a live host yet: the live client returns no `newProjectsRoot` and no publish targets. The request is fixed and tested, and the page still needs that data.
- Links in Markdown tables and small text need the `openURL` change of lane I4 (`14c02c4483`), which is not in this branch.
- The relative time in the header ("Updated 3d") comes from the shared date formatter and is not translated in every language. The Code, Tests and Docs labels of the change breakdown are English.
- The files sheet, the list filters, the edit form, the review and comment forms and the reviewer and label pickers keep some English. They are separate screens outside D4-NEW-21.

## Checks

- Baseline `swift test` before any edit had 3 failures: `Build20FfiWire1CoreSupervisorTests.testCGateR1_P1_3_WatchdogRespectsHealthyExponentialBackoffWithoutClobbering`, `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway`, `Build24IntegrationTests.testTheThreadsTabShowsNoMadeUpFace`.
- `swift build --build-tests` at `00272b8647`: 0 warnings. Full `swift test`: 5382 XCTest tests with 2 failures, both in the baseline, and 871 Swift Testing tests passed.
- `GOAT2Native` Debug Simulator build at `00272b8647`: succeeded, 0 warnings.
- `check-native-mobile-ratchets`: 0 / 0. `check-discipline`: 0 findings.
- Detail rendered headless in German, Korean and Russian. German and Korean were looked at.
- NOT RUN: `check:ratchets` for the whole repository, because this worktree has no `node_modules` and the disk was close to the 40 GB limit.
- NOT RUN: the new actions against a live host or on a booted Simulator.
