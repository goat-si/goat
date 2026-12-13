# Mobile Part 12 Cut R4: Labs flags on by default

Base: `origin/goat2` at `82fa011ed01`. Owner approved for `20261213.4` after live iOS TestFlight and a physical
Android 16 device ran all four flags with `Active now.` and no crashes or ANRs.

## Decision

- `apps/mobile/src/perf/part12Flags.ts` keeps each flag's safe value first in `PART12_FLAG_VALUES` and adds a
  separate `PART12_DEFAULT_FLAGS` (`clientCore=rust`, `feedThread=native`, `feedBot=native`,
  `conversationCache=on`). A launch with no override runs the defaults; the manual kill, the crash-loop guard
  (`CRASH_LOOP_LIMIT = 2`, `HEALTHY_AFTER_MS = 10_000`) and a storage error still run the safe values.
- The crash-loop counter still keys on "differs from the safe values", so a default-on launch is counted.
- Launch `source` is now `defaults` when every flag equals its default and `overrides` otherwise.
- Settings -> Labs: the switch shows the override on top of the default. Off stores the safe value
  (`rn` / `off`); back on clears the override. Reset all clears overrides, kills and the streak, so the defaults
  return. "Turn back on" shows its note while any flag will run off its safe value.
- Unlinked builds are unchanged: each call site (`client-core.ts`, `threadFeedNativeGate.ts`, `GoatBotScreen.tsx`,
  `runtime.ts` via the cache module) still requires the native module, and Labs shows `Not included in this build.`
- Reset dialog copy changed to "Every Labs feature goes back to its default the next time GOAT starts." in all 9
  locales (key `bb4c7362173c8d7d` replaces `ad9a40ae40cd7940`).

## Verification

- `vp test run --project unit src/perf/ src/features/settings/ src/connection/client-core.test.ts
  src/reactCompilerCoverage.test.ts src/i18n/catalogs.test.ts`: 56 files, 2297 tests, 0 failures.
- `vp test run --project unit src/features/threads/threadFeedNativeGate.test.ts src/features/goat-bot/
  src/connection/`: 98 files, 737 passed, 1 skipped, 0 failures.
- `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint` on the changed files, `pnpm run check:i18n`,
  `check-frontend-layers.py --changed origin/goat2`: all exit 0.
- NOT RUN: Release Hermes simulator boot and screenshot for this head (device runs were done by the owner on the
  release candidate before this change was written).
