# 2026-12-16 Mobile thread Board: Thread actions entry, /board, quiet board wake rows

Owner feedback from iPhone 20261215.2 dogfooding: the Board strip under the thread header cost a row above the
feed. Follow-up of #6102 (C07b) and devlog 2026-12-15-board-cycle08-load-proof.md open gap 3.

## Decisions

- No strip: MobileBoardHost (apps/mobile/src/features/board/MobileBoardHost.tsx) renders only the Board sheet.
  The glass overlay inset it fed (threadTopAccessoryInset.ts, read by ThreadDetailScreen) is gone with it.
- One small store, apps/mobile/src/lib/threadBoardEntry.ts, keyed by scopedThreadKey: the host publishes
  {needsYou, active, open} while the board is ready or known-but-failed. It lives in lib (shell) because the
  header, composer and feed would otherwise import the board barrel and with it the native board bridge.
- Thread actions (ThreadHeader.tsx): "Board" is the first item while an entry exists; its quiet second line
  (iOS menu description, Android menu subtitle) reads "N need you · M active" and is omitted at 0/0. A failed
  known board still shows the item; the sheet then offers Try again.
- /board (use-composer-command-menu.ts, composerSendIntercept.ts, ThreadComposer.tsx): offered only while the
  entry exists; it replaces a provider's own /board in the menu, and a typed standalone /board is caught on send.
- Wide (>=700pt): unchanged inside the sheet (MobileBoardAdaptiveSplit), reached from the same item and /board.
- ThreadScreenHost keys MobileBoardHost by environment and thread, so a thread switch closes an open sheet.
- Board wakes: a user input with createdBy "system" whose text starts with "[board wake] " (goat2-board wake.rs
  BOARD_WAKE_TEXT_PREFIX) renders as BoardWakeEventRow ("Board update" + time, opens the Board), never a bubble.
  The native feed already falls back to the JS renderer for system inputs (threadFeedNativeRowMapper).
- Copy: "Board update", the needs-you plural and "{count} active" in all 9 catalogs through
  apps/mobile/scripts/sync-board-i18n.mts. Slash command descriptions stay plain English like the others.

## Audits

- Plan audit (codex gpt-6.1-terra, high): NEAR-PASS. P1 provider /board collision folded; P2 thread switch
  folded (keyed host); P2 i18n: new gt copy synced, ICU plurals exercised by the header test with the real GT
  runtime ("2 need you · 3 active").
- Review round 1 (codex gpt-6.1-terra, high) on 1fdc6f1fc7: FAIL. P1 a board wake from a board the thread only
  joined opened the thread's own Board: the row now opens it only when the wake names that board
  (boardWakeBoardId vs the entry's boardId, which useMobileBoard now exposes). P2 /board during a queued edit
  dropped the edit: not offered while editing. P2 a reload unmounted an open sheet and reopened it later: the sheet
  stays open with a spinner while loading and closes only when the board is gone. P3 English command description:
  kept, as for every other slash command description.
- Review round 2 (same reviewer) on 8463461f37: NEAR-PASS, no P0/P1.
- Release Hermes simulator proof on b45aa9c405 (GOAT Dev iPhone, paired scratch Dev host, `--open-thread board`):
  the Board strip is gone and the wake row is a quiet "Board update" notice, but the Thread actions Board subtitle
  showed the raw template `{count, plural, one {# needs you} other {# need you}} · 3 active`. Cause: GT formats
  plurals with Intl.PluralRules, which Hermes on iOS lacks; gt-i18n catches the error and returns the template
  unformatted, so every ICU plural through `useSafeGT` reached the screen raw in Release builds (unit tests use
  `fallbackTranslate`, so none caught it). Fix: `SafeGTBridge` finishes whatever GT left in ICU plural/select form
  with `fallbackTranslate` (`finishTranslation` in `apps/mobile/src/i18n/safeGT.ts`), red-first in
  `I18nProvider.test.tsx`. Locales whose plural rules differ from English (ru few/many) get the English one/other
  choice until Hermes has Intl.PluralRules.
- Merged origin/goat2 at 00b1cb337d (#6130, Board steer and join) once: MobileBoardHost keeps this PR's sheet
  (no strip, published Board entry, loading and retry states) with #6130's per-board steer state
  (`state`/`update`, `EMPTY_BOARD_STEER`); MobileBoardSteer.test.tsx opens the sheet through `openBoard` instead of
  the removed pill.

## Open Gaps

1. P2 (review r2): a wake row from a board the thread only joined is a plain "Board update" line; it does not name
   that board or its event (web's system_notice shows the raw text). Next step: show the originating board's
   title, or open that board once the phone can show a joined board.

## Verification Proofs

See the PR for the exact head and gate output.

NOT RUN: Release Hermes simulator proof on mac-studio (no Xcode: build-goat-pen-rs.sh preflight ios reports
"no iOS SDK"); handed to the coordinator.
