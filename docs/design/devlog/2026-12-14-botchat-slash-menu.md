# BotChat slash menu on first open

## Reproduction and cause

Release CI run 49141544549 reported a missing `/model`. On `3d207004354c`,
`pnpm --filter @goat2/web exec vitest run src/bot-home/BotChat.test.tsx` reproduced
the failure at `apps/web/src/bot-home/BotChat.test.tsx:450` (1 failed, 7 passed).

A local probe observed the editor receive `/` and emit a `slash-command` edit.
The first DOM read found no menu. After the import settled, the same editor still
held `/` and the menu listed `/model`, `/clear` and `/status`.

`apps/web/src/surfaces.ts:123-129` loads the menu on first open with a null
Suspense fallback. Git blame traces that change to `ed7dc952df3` (#5882).
The wrapper and test were unchanged from `2a3a8a6916d7` to `3d207004354c`.
The new Tab handler in `apps/web/src/composer/composerListIndent.ts:131`
returns early for other keys. A single microtask could finish before the import.

## Fix and verification

On `goat/1b36ac8d`, `704474554a` awaits `vi.dynamicImportSettled()` inside
React `act` after the paste. Production loading and all command assertions stay intact.
Restoring the original wait reproduced the failure again. With the fix, the same
BotChat command passed all 8 tests, including IME handling, the coding-only
exclusions and sending `/foo` unchanged.

- `pnpm --filter @goat2/web exec vitest run src/composer/ComposerTriggerMenu.test.tsx src/composer/ComposerTriggerMenu.motion.test.tsx src/composer/composerTriggers.test.ts src/composer/useComposerTriggerSources.test.ts src/composer/UnifiedComposerMentions.test.tsx src/composer/composerListIndent.test.ts` passed 82 tests across 7 files.
- `pnpm -r typecheck`, `pnpm lint:oxlint` and `pnpm check:ratchets` exited 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD` reported zero findings.

NOT RUN: Release CI and browser E2E. This change only synchronizes the jsdom test.
