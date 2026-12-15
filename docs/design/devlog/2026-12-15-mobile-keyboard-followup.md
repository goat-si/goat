# Mobile GOAT Bot composer: per-keystroke work follow-up

## Goal
Cut avoidable JS work done on every keystroke in the GOAT Bot message box
(`apps/mobile/src/features/goat-bot/GoatBotComposerPane.tsx` and its settings-sheet hook) without changing what the
box does: Korean IME composition, focus handoff, selection, disabled Send, draft ownership and recovery, paste,
background and hide all keep their current code paths.

## Baseline
- **Base commit:** `4e676e523da0` (lane `goat2_mobile1215_typing`).
- **Work class:** C2 (two goat-bot files, two new tests, two lines in the react test list; no native, contract or host
  change).
- **Measurement:** the `react` Vitest project compiles sources with the React Compiler using Metro's iOS release
  caller (`apps/mobile/vite.config.ts`, `mobile-release-react-compiler`), so render and rebuild counts below are the
  memoization the shipped app gets.

## What ran on every keystroke (red at base)
1. **The chat's + menu re-rendered.** `GoatBotComposerMenu` got `onNewRoutine={() => draft(...)}`, and `draft`
   depends on `text`; its pick target came from `files.target(...)` built in render. With the compiler on, 4
   keystrokes rendered the menu 4 times
   (`GoatBotComposerPane.typing.test.tsx`: `expected 4 to be +0`).
2. **The model list behind the model settings sheet was rebuilt.** `useGoatBotSettingsSheet` built the settings
   session in render with `prompt: text`, which calls `buildModelOptions` (a walk over every provider and model)
   plus `groupByProvider` and the option descriptors. 4 keystrokes rebuilt it 4 times
   (`useGoatBotSettingsSheet.typing.test.tsx`: `expected 4 to be +0`). The hook also returned a new open handler each
   keystroke, so the model pill element in `GoatBotComposer` changed with every letter.

Not changed, with reasons:
- Selection and content-size events: native already sends one change event per keystroke, emits a selection event
  only for pure caret moves, and drops content-size changes under 0.5 pt
  (`modules/goat-composer-editor/ios/GoatComposerEditorView.swift` `textViewDidChangeSelection` and
  `emitContentSizeIfNeeded`; Android `GoatComposerEditorView.kt` `selectionListener` and
  `emitContentSizeIfNeeded`). A JS-side dedupe would remove nothing.
- The shared editor wrapper `src/native/GoatComposerEditor.ios.tsx` sends `controlledDocumentJson` to native on
  each accepted event; native ignores echoes. That file is shared with the coding composer and owns the IME and
  replacement race protocol, so it stays out of this slice.

## GOAT 1 comparison
`~/Developer/goat` `origin/dev` `bd37d35b333`, `apps/mobile/src/features/goat-bot/GoatBotScreen.tsx`: the v1 bot
composer had no model settings sheet and rendered `GoatBotComposerMenu` with the same inline
`onNewRoutine={() => draft(...)}` from a screen that re-rendered on every keystroke, so v1 paid the menu cost too and
there is nothing to lift. v1 stored the editor height as a number (`setInputHeight`), so identical heights bailed
out; GOAT 2 gets the same effect from the native 0.5 pt filter.

## Change
- `GoatBotComposerPane.tsx`: New routine is a `useStableCallback` that calls `draft` with the box as it is when
  pressed (the `canSend` gate is unchanged). The pick target is memoized on `files.target`, the upload limit and the
  draft's `attachments`, because the target captures the file count when built. Paste still builds its target at
  paste time.
- `useGoatBotSettingsSheet.ts`: `buildModelOptions` is memoized on the server config and the bot's model selection.
  The session is built only when the sheet is presented (open, or the present effect while it is active, whose
  dependency list still includes the prompt), with the prompt of that moment. The returned open handler is one
  `useStableCallback` for the life of the chat; it is returned under the same conditions as before.

## Verification (fresh, on the final source)
- Regression red at base, green after (`--project react --maxWorkers=2`):
  - `GoatBotComposerPane.typing.test.tsx`: + menu renders per 4 Korean keystrokes 4 -> 0; editor still renders each
    keystroke; box holds `안녕하세요`.
  - `useGoatBotSettingsSheet.typing.test.tsx`: `buildModelOptions` calls per 4 prompt changes 4 -> 0; one open
    handler identity across them; opening presents the latest prompt; a prompt change while open is presented again.
- `pnpm exec vp test run --project react --maxWorkers=2 src/features/goat-bot/`: 103 files, 1151 tests passed.
- `pnpm exec vp test run --project unit --maxWorkers=2 src/features/goat-bot/ src/reactCompilerCoverage.test.ts
  src/native/GoatComposerEditor.ios.test.tsx src/native/composerEditorRevision.test.ts`: 65 files, 2571 tests passed
  (the compiler coverage check reports no bailouts for the changed files).
- `pnpm exec tsc --noEmit -p tsconfig.json` in `apps/mobile`: exit 0.
- `pnpm lint:oxlint` on the changed files: exit 0, no findings.
- NOT RUN: simulator or device proof (Release Hermes boot, Korean IME typing, paste, background and hide on
  `GOAT Dev iPhone` and the Android AVD). The lane brief assigns device proof, integration and landing to the parent.
- NOT RUN: opt-in CI (`ci:mobile`); no push or PR from this lane.

## Residual risk
- Render counts come from the compiled Vitest DOM harness, not from a profiler trace on a device; the native editor and
  keyboard frame cost are unchanged by this slice.
- The memoized pick target follows `attachments` identity. On the parked-draft path that array is rebuilt on every
  shelf notification, so the target is rebuilt at least as often as the file count can change.
