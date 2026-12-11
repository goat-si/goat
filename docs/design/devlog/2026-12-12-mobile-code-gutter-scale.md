# Mobile: scale the code gutter with the code size and system text size

## Problem

`resolveMobileCodeSurface` in `apps/mobile/src/lib/appearancePreferences.ts` scaled the line-number font and row height
with the code font size, but kept `gutterWidth` at a fixed 46. A 4-digit line number at code size 18 (line numbers
18px) needs about 57px with the 12px trailing padding, so it ran into the code. In the React Native source rows
(`SourceFileSurface`), line numbers also follow the system text size inside that fixed width, so they overflowed at
large Dynamic Type sizes even at the default code size.

## Change

- `resolveMobileCodeSurface(codeFontSize, fontScale = 1)`: `gutterWidth = max(46, round(46 * codeScale * fontScale))`.
  It never gets narrower than the default, because the trailing padding does not shrink with smaller digits.
- `useAppearanceCodeSurface`: `codeSurface` (React Native rows) takes the window `fontScale`. The native source
  and review diff styles use a surface with scale 1, because Android's native view multiplies the gutter by its own
  text geometry scale and iOS draws at the given sizes.

## Proof

- RED on origin/goat2: `pnpm --filter @goat/mobile exec vp test run src/lib/appearancePreferences.test.ts` fails with
  `code 8px at system scale 2: expected 46 to be greater than or equal to 51.68` and `expected 46 to be 69`.
- GREEN: that file, 4 passed; `src/lib src/features/review src/features/files src/features/diffs src/features/settings
  src/features/threads src/features/usage/fleet src/features/notes/live-editor src/startupModuleGraph.test.ts`:
  393 files, 2947 tests passed.

NOT RUN: iOS Simulator and Android emulator captures of the source and diff views at code size 18 and at the largest
accessibility text size.
