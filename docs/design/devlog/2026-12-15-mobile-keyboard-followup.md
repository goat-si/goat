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

## Follow-up: no model list before the sheet is presented

Review of `18abb36af82` found that the `useMemo` added there built `buildModelOptions` whenever the chat had a server
config and a model, including for a bot whose model cannot change and for a sheet that was never opened. At
`4e676e523da0` that case built nothing, so this was a regression for read-only bots. The fix goes further than that
base: the list is built only when the sheet is actually presented.

- `useGoatBotSettingsSheet.ts`: the list is built inside the session builder, which runs only on a press or in the
  present effect while the sheet is active. It is kept in a ref keyed on owner id, config identity and the model
  selection, so reopening with the same config and model reuses it, and a new config while open rebuilds it. The ref
  belongs to this chat's hook instance, so nothing is shared across owners.
- The open handler returns early unless the menu's model can change now, so a handler held from an earlier render
  presents nothing after the chat switches to a read-only, saving-elsewhere or missing menu. The previous version
  presented in the saving-elsewhere case.
- Building on the first press costs one model-list walk at press time, less than every keystroke paid at
  `4e676e523da0`, so the press stays lazy instead of falling back to memoizing only when presentable.

GOAT 1 (`bd37d35b333`): the bot composer has no model settings sheet and never calls `buildModelOptions`. The callers
are picker screens that memoize it (`apps/mobile/src/features/notes/NoteStartWorkRouteScreen.tsx:96`,
`apps/mobile/src/features/settings/ScheduledTaskPickerScreens.tsx:31`), so there is nothing to lift.

Proof (`--maxWorkers=2`):
- `useGoatBotSettingsSheet.typing.test.tsx` rewritten with three cases. At `18abb36af82` two fail: a read-only bot built
  the list (`expected 1 to be +0`) and a held handler presented after a switch to a saving-elsewhere menu (present
  called 2 times). The middle case passes there and guards behaviour that already worked: first press builds once,
  reuse after close and reopen, latest prompt and config while open, settings edits write through the bot. All 3 pass
  after the fix.
- `pnpm exec vp test run --project react --maxWorkers=2 src/features/goat-bot/`: 103 files, 1153 tests passed.
- `pnpm exec vp test run --project unit --maxWorkers=2 src/features/goat-bot/useGoatBotSettingsSheet.test.tsx
  src/features/goat-bot/goatBotSettingsSession.test.ts src/reactCompilerCoverage.test.ts`: 3 files, 2066 tests passed
  (no compiler bailout from the ref read inside the builder).
- `pnpm exec tsc --noEmit -p tsconfig.json` in `apps/mobile`: exit 0. `pnpm lint:oxlint` on the two files: exit 0.
- NOT RUN: simulator or device proof (parent lane), opt-in CI.

Limits: the cache compares config by identity, so a config object that is recreated with equal content rebuilds the
list once on the next presentation. A held handler on a menu that is changeable again presents the current session,
which is the intended behaviour.
