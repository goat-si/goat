# Android sweep fixes

## Goal

The Android findings of the full check are gone: Back works in every sheet, typed text is not lost, settings are found by
their translated names, and the app no longer says things it does not know.

## Baseline & Audit Evidence

- Baseline `9232afecb70` (`goat2`, 2026-12-25). The findings were reported on `26cc5058d5e` with a seeded scratch host.
- Observed: Back did nothing on the model picker. The `BackHandler` inside a sheet registered with the page's own Back
  dispatcher, and a sheet has a window of its own, so its key never came there. The thread board, the inline review comment
  and the QR approval used the same code.
- Observed: the message menu and most of the limit card had been translated by #7369 after the check. One sentence of the
  limit card was still English, because it comes from the computer (`crates/goat2-host-ports/src/core/usage_limit.rs:20`).
- Observed: at the largest text Android 14 enlarges small text more than large text, so one proportional step does not make a
  name fit.

## Decisions

- `GoatSheetBack` listens in the window of the sheet. All four sheets use it. The picker still folds to its first page
  before it closes, and signing a QR approval still cannot be left with Back.
- One discard question (`GoatDiscardGuard`) for the forms: memory file, new and edited issue, inline and diff comment, new
  bot, member bot, bot profile, AI report, branch edit. Pull request drafts are stored on their own and stay as they were.
- Settings search reads the name on the screen, the English name and the former words. Chinese, Japanese and Korean match
  inside a word.
- A new bot has three separate reasons: not known yet, no permission, no model (`BotCreateBlock`).
- A limit without a reset time says only that the provider named none. The words "at the time shown" are dropped on the
  phone, the shared Rust text is unchanged.
- "Never delete" and its longer translations did not fit their button and still read "Never". The button now takes two lines.
- A computer that no longer knows the phone offers pairing. "Retry" could not help there.
- `fittingLabelStyle` makes the names of the tab bar and of the Library switch smaller together when the longest does not fit.
- Pull requests and Issues keep their two different headers. Making them one screen is a design decision of its own.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/sweep-android` | Lane ANDROID | `apps/mobile-android` and this entry | app code `20955546331` (2026-12-25) |

## Verification Proofs

All on `20955546331` unless said otherwise. The commit after it adds only this entry.

- `:app:testPreviewDebugUnitTest`, with the Compose tests in their own JVMs and the word tests: passed.
- `pnpm check:parity`: 0 findings, 80 client parity pairs with 0 findings. `pnpm check:ratchets`: passed.
- With `GoatSheetBack` switched off, 13 of the 17 tests in `SheetBackTest` and `FormsAskBeforeClosingTest` fail.
- Emulator with a seeded scratch host, driven through Phone Use: Back by button and by gesture on the model picker and the
  thread board, the discard question in the memory file, new bot and board plan, the decision history, settings search in
  Korean and English, the project menu, the limit card, an upright tablet, and the largest text.
- Pictures of 11 screens, each in Korean and English, light and dark.
- `:app:contactSheetPreviewDebug` (not in CI): 9 of 146 fail on `bd5da7cd147`. The same 9 fail at the same lines on the baseline.

NOT RUN: Back by hand on the inline review comment and the QR approval (no such data on the scratch host, Compose tests only).
NOT RUN: a computer that revokes the phone, on the emulator (unit tests only).
NOT RUN: the opt-in `ci:mobile` jobs, and Rust tests (no Rust change).

## Open Gaps

- "now", "3m" and "1.5s" stay English in other languages. iOS has no translations for the units either.
- Issues has its own texts only in Korean and English (`features/issues/IssuesStrings.kt`).
- The message that stayed "waiting" after the connection came back did not happen again: with the host paused and resumed it
  went out by itself.
