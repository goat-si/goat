# Android UX batch integration (2026-12-26)

Integration of seven reviewed Android fix branches onto `goat2` in one branch, `feat/android-ux-batch-20261226`, opened
as a draft PR. The coordinator merges it after the desktop release freeze.

## Inputs

A git bundle of seven branches (bundle SHA-256 `5b3dccc8...f370`, `git bundle verify` OK), merged `--no-ff` in this order
onto `origin/goat2` at `7621d07a06`:

| # | Branch | Head | Devlog |
|---|---|---|---|
| 1 | `fix/android-pinned-threads-top` | `b68b3114ce` | `2026-12-26-android-pinned-threads-top.md` |
| 2 | `fix/android-bots-tab-stability` | `8bc6a7ca24` | `2026-12-26-android-bots-tab-stability.md` |
| 3 | `fix/android-composer-photo-and-pill` | `cc2db9ebe6` | `2026-12-26-android-composer-photo-and-status-pill.md` |
| 4 | `fix/android-ime-keyboard-hangul` | `641a399ffc` | `2026-12-26-android-ime-keyboard-hangul.md` |
| 5 | `fix/android-media-zoom-and-artifact-copy` | `28b2f3d653` | `2026-12-26-android-media-zoom-and-artifact-copy.md` |
| 6 | `fix/android-hitboxes-pip-and-bot-dock` | `709c9a7b5c` | `2026-12-26-android-hitbox-safety-and-bot-dock.md` |
| 7 | `fix/android-korean-copy-and-rpc-errors` | `3ad3597d06` | `2026-12-26-android-copy-l10n-audit.md` |

## Conflicts and how they were resolved

Merges 1-5 were clean. Two files conflicted:

- `features/liveview/overlay/Wave11FThreadSurfaces.kt` (merge 6, 3 + 6). Branch 3 moved the preview chips into the status
  pill and left one browser card in the dock strip. Branch 6 made the card's close button hide the card for the session
  instead of closing the tab on the computer. The result keeps branch 3's layout (one card, early return without a card)
  with branch 6's `onHide = { BrowserFloatHiddenCards.hide(...) }` in place of branch 3's `closeTab` call.
- `features/bots/chat/GoatBotChatScreen.kt` (merge 7, 6 + 7). The result keeps branch 6's shared dock column
  (`GoatBotChatDocksColumn`) and applies branch 7's `botApprovalCopy().message(message)` to the action error notice.

The other six overlap files listed in the brief merged without conflict.

A line check over every file each branch touched found every line a branch added in the merged tree, except the two
replacements above, and no line a branch deleted brought back. No string resource name is defined twice in any of the
nine locales. The Korean steer labels are `추가 지시` and `추가 지시 · 아직 안 읽음` (`values-ko/strings_b23_threads.xml`).

## Merge-integrity review

Codex `gpt-6.1-terra`, reasoning effort high, read-only.

- Round 1: FAIL, one P1. The status pill's sheet (branch 3) closed a remote browser tab on one tap and did not check
  operate permission. That skipped the confirmation and recheck branch 6 added to the live view
  (`RemoteBrowserScreen.kt`).
- Fix `dd8b0ec30e`: the sheet asks with the live view's dialog and copy, offers Close only when the person may operate
  the thread, and checks that and the tab again on confirm. The host still closes only for live control access.
  `ThreadActivityPillTest` covers asking, cancel, confirm and a person without operate permission. It failed 2 of 9 on
  the code before the fix and passes 9 of 9 after.
- Round 2: PASS, no P0/P1. The reviewer confirmed the host rechecks the grant before closing
  (`ws/live_view_control.rs`, `host-screen/live_control/close.rs`).

## Verification (JDK 17, lidge)

All on the final tree, JDK 17.0.21 (CI's version for these jobs), `--no-daemon`, Gradle heap 4 GB, Kotlin daemon 8 GB.

| Check | Result |
|---|---|
| `node scripts/check-native-mobile-ratchets.ts --android` | exit 0, 3/3 PASS |
| `:app:testPreviewDebugUnitTest` | 6,047 tests, 30 skipped, 0 failures, 0 errors |
| `:app:testPreviewDebugComposeUnitTest` | 780 tests, 1 skipped, 0 failures, 0 errors |
| `:app:testProductionDebugUnitTest` | 6,047 tests, 30 skipped, 0 failures, 0 errors |
| `:app:testProductionDebugComposeUnitTest` (runs with the task above) | 778 tests, 1 skipped, 0 failures, 0 errors |
| `:app:contactSheetPreviewDebug` filtered to the 3 contact-sheet tests the batch changed | 3 tests, 0 failures |
| `:app:compilePreviewReleaseKotlin` | BUILD SUCCESSFUL |
| `:app:compileProductionReleaseKotlin` | BUILD SUCCESSFUL |

### Shared-JVM failure found and fixed

The first full runs failed 4 tests of `Beta24ThreadOpenScreenTest` in both `testPreviewDebugUnitTest` and
`testProductionDebugUnitTest` (6,089 tests each). Findings:

- The class passes 14/14 alone on the merged head, so the screen itself behaves.
- Replaying the 95 classes that ran before it, plus it, fails the same 4 tests on the merged head and passes on
  `goat2` `7621d07a06`.
- Halving that list found no single class that causes it.
- A larger JIT code cache did not fix it. One production run passed with it, but the preview run still failed.

This matches the stuck Compose dispatcher described above `isolatedComposeRobolectricPatterns` in
`apps/mobile-android/app/build.gradle.kts`. Commit `e61ac2bb46` adds `Beta24ThreadOpenScreenTest` to that list, along
with the three Compose tests the batch added to the shared JVM (`AndroidHitboxSafetyTest`,
`ComposerAttachmentTapTargetsTest`, `ThreadActivityPillTest`). That is the same mechanism branch 5 used for its own tests.
Test totals did not change: 6,827 preview and 6,825 production, before and after. All four classes pass in the isolated
task.

A first attempt that compiled three variants in one 6 GB Kotlin daemon stalled in garbage collection and was stopped.
After that, each compile ran in its own Gradle call.

NOT RUN: `:app:testDevDebugUnitTest` and `:app:assemblePreviewDebug` (CI's `ci:mobile` job runs them).
NOT RUN: emulator or device captures of the changed screens, and the Light/Dark native screenshot upload that
`pr-evidence` asks for.
NOT RUN: any signed APK, AAB or release upload (held back on purpose while the desktop release freeze is on).

