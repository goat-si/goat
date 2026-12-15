# Persistence banner in the composer dock (web and mobile)

## Problem

On the integration base `198f9b300c1` the web thread pane drew persistence status as a free row
above the composer (`apps/web/src/threads/thread-mode/ThreadColumn.tsx` rendered `persistence.status`
outside `bannerDock`, styled by `[data-persistence-status]` in `apps/web/src/providers/focus.css`). It
did not line up with the Goal banner, which is a `ComposerBanner` attached to the composer. Mobile drew
a separate pill in `useThreadPersistence.tsx` below `ComposerStatusBanners`, in another style from
`ComposerGoalBanner`.

## GOAT 1 comparison

GOAT 1 (checked at `98ff572b9c2`) has no persistence mode. Its Goal is a `ComposerBannerStack` item
from `goalBannerItem` (`apps/web/src/components/chat/ThreadActivityBanners.tsx:101`, used at
`apps/web/src/components/chat/useThreadLifecycle.tsx:611`), the pattern GOAT 2 web lifted. GOAT 1
mobile has no composer status banners. The Goal surface on each platform is therefore the reference.

## Design

| Layer | Change |
|---|---|
| Core / contracts | None. Eligibility, scope keys, the 15 s confirmation wait and the command paths stay in `useThreadPersistence` on both platforms. |
| Web | `apps/web/src/composer/PersistenceComposerBanner.tsx` draws the status with `ComposerBanner` Attachment, Root, Row, Icon, Content and Actions and ghost `Button size="xs"`, the primitives of the Goal item. `ThreadColumn.tsx` passes it into `bannerDock` through the stack's attached slot beside the queued messages. That slot is always drawn, so Pause, Resume and Stop never fold behind the stack's peek when Goal or an urgent notice is in front. The floating row and its CSS are gone. |
| Mobile | `ComposerStatusBanners.tsx` draws `ComposerPersistenceBanner` in `ComposerGoalBanner`'s card, with a monochrome `infinity` symbol (`pause` while paused; Android map in `AppSymbol.tsx`), a semibold title and text actions with 44 pt targets. `useThreadPersistence.tsx` returns a model; `ThreadDetailScreen.tsx` passes it, keeping the draft-mode status and the provider subagent exclusion. |

Order on web: stack peek, persistence, queued messages, front notice such as Goal, composer.
Order on mobile: background work, Goal, persistence, tasks.

Readability: on both platforms the title and state wrap instead of truncating, so 320 pt and 360 pt
phones, large type and long translations (Russian "Режим продолжительной работы · Используйте элементы
управления целью") keep both parts. On mobile the actions move to their own line once the text would get
narrower than 160 pt. A pending Pause or Resume keeps its place, disabled, so Stop and the text do not
shift while the host confirms. The paused glyph replaces infinity while paused.

## Verification

Regressions that failed on the base layout and pass now:

- `apps/web/src/threads/planMode.component.test.tsx` "keeps goal and stop controls independent": one
  `[data-persistence-status]`, inside the composer's `composer-banner-attachment`, outside the collapsed
  stack, beside an active Goal, Stop enabled. Failed with the base `ThreadColumn.tsx` and
  `ThreadPersistence.tsx` ("expected null not to be null").
- `apps/mobile/src/features/threads/ComposerStatusBanners.test.tsx` (order after Goal, infinity and
  pause glyphs, actions, disabled pending action, nothing when off) and
  `ThreadDetailScreen.parity.test.tsx` (exactly one banner reaches the status banners). Both failed with
  the base mobile files.

Results on the final head:

- Web unit: 6 files, 76 tests passed (`planMode.component`, `ThreadComposerBannerStack`,
  `threadComposerBanners`, `persistencePaletteItems`, `ModelChip`, `persistenceTarget`).
- Web e2e `apps/web/e2e/persistence-mode.spec.ts`: 3 passed (light and dark flows with dock placement,
  composer-width bounds and a 520 px step, plus keyboard and palette). Light, dark, paused and narrow
  captures were inspected.
- Mobile unit: `ComposerStatusBanners` and `ThreadDetailScreen.parity`, the threads and UI folders,
  colour class coverage and locale catalogues passed.
- Web and mobile typecheck, `pnpm check:ratchets` (React Compiler bailouts and native title tooltips
  included), `pnpm lint:oxlint`, `pnpm check:i18n`, `check-web-flat.mjs` and
  `scripts/check-discipline.ts` passed.

NOT RUN: iOS Simulator and Android emulator renders (the coordinator owns the paired-simulator proof),
packaged desktop app, hosted CI.

