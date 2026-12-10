# Mobile thread composer bounce on Send

## Goal

Sending from a mobile thread while the composer is expanded (multi-line draft, keyboard open) lowers
the composer to its one-line `Ask anything` pill in one smooth motion, with no stutter, second drop
or placeholder sliding in late. Reported on a real iPhone (IMG_3320): right after Send the composer
"bounces and drops" with a freeze-like hitch.

## Baseline & Audit Evidence

- Baseline: `079b148782` (`origin/goat2`, 2026-12-10). Branch: `goat2_mobile-composer-send-bounce`.
- Reported: the symptom and screenshot above (owner, 2026-12-10). No device trace was available.
- Inferred from code, then proven by the RED tests below:
  1. `apps/mobile/src/features/threads/useCompactComposerEditor.ts:24` (at `079b148782`) sized the
     editor from the last `onContentSizeChange` report even after the value became empty. Send clears
     the draft (`apps/mobile/src/state/use-thread-composer-state.ts`, `clearComposerDraftContent`
     right after `enqueueThreadOutboxMessage`) before the native editor reports its one-line size. The
     collapse therefore started with the editor still at its multi-line height: the pill shrank while
     the empty editor (and its placeholder, drawn at the editor's top) stayed tall and clipped above it.
  2. `useCompactComposerEditor.ts:60-88` (at `079b148782`) drove the editor height, pill height and
     rise from one layout effect. When the late one-line report changed only the editor height, the
     effect restarted all three `withTiming`s, so the pill and the rise began their 180 ms ease again
     from rest mid-collapse, and the editor dropped a second time. Observed RED timings after Send:
     `[80, 44, 0, 36, 44, 0]` (editor 80 then 36; pill 44 twice; rise 0 twice).
  3. Why the report is late on a device: Send runs, in one JS turn, the outbox enqueue (optimistic
     row and feed re-render), the draft clear and `setSendingWithKeyboard`, then the anchor update a
     microtask later (`ThreadDetailScreen.tsx` `handleSendMessage`), then the keyboard dismiss and
     blur. While the JS thread is busy the effect's two-frame wait elapses before the native size
     event is handled, so the restart path in (2) was the common case. Inferred, not traced.
- Checked and ruled out as the composer's own motion: the floating `Working for` / `Starting …`
  control is absolutely positioned (`floating-working-control.tsx`) and the cards above the composer
  grow upward from a bottom-anchored overlay, so neither moves the pill. `useSettledComposerHeight`
  (`ComposerSlot.tsx`) commits one screen render 220 ms after the pill stops; with (2) fixed the
  pill stops sooner and that render happens once. Send does dismiss the keyboard
  (`ThreadDetailScreen.tsx` `handleSendMessage`), and `KeyboardStickyView` carries the pill down
  with it; that drop is intended and follows the keyboard curve. Its offset and the composer's bottom
  inset do not change on Send. GOAT 1's `useCompactComposerEditor.ts` has the same stale size and
  joint effect, so this is lifted behavior, not a GOAT 2 regression.

## Decisions

- An empty editor counts as one line (`contentHeight` is 0 when `value` is empty), so the first
  render after Send already targets the one-line height and a late report changes nothing.
- One layout effect per animated value, each retimed only when its own destination changes; the
  two-frame wait for wrapping at the destination width is kept (`afterWrapResolves`), and the rise
  generation still guards stale completions.
- Native editor modules, GOAT Bot files and `ThreadDetailScreen.tsx` are unchanged (other lanes own
  the native editor and GOAT Bot; the screen's send path was not the source of the pill motion).
  `GoatBotComposer` uses the same hook and gets the same fix.

## Verification

- RED on `079b148782`: `apps/mobile/src/features/threads/useCompactComposerEditor.send.test.tsx`
  (iOS path, manual animation frames) failed 2/2: the stale 80 target and the restarts above; a
  fourth-line growth also restarted the rise (`[102, 154, 1]`).
- GREEN on the branch: same file 3/3 (the third covers a collapse undone inside the two-frame wait,
  which must still finish the rise), with the existing `useCompactComposerEditor.test.tsx`.
- Independent review: Codex `gpt-6.1-terra` xhigh, round 1 APPROVE at `4457f2a0bf`, no P0/P1; its
  two P2s (a test name, the keyboard sentence above) are fixed in the next commit.
- Gates on the final head are listed in the PR description.
- NOT RUN: iOS Simulator / Android emulator run and the PR simulator screenshot (the lane host has
  neither; a maintainer boots the head for the PR Evidence check).
- NOT RUN: on-device frame trace of the original jank.

