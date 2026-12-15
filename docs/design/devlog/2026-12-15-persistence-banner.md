# Persistence banner in the composer dock (web and mobile)

## Problem

On the integration base `198f9b300c1` the web thread pane draws persistence status as a free row
above the composer (`apps/web/src/threads/thread-mode/ThreadColumn.tsx` renders `persistence.status`
outside `bannerDock`; `apps/web/src/providers/focus.css` styles `[data-persistence-status]`). It does
not line up with the Goal banner, which is a `ComposerBanner` attached to the composer. Mobile draws a
separate pill (`useThreadPersistence.tsx`) below `ComposerStatusBanners` in another style from
`ComposerGoalBanner`.

## GOAT 1 comparison

GOAT 1 (`~/Developer/goat` at `98ff572b9c2`) has no persistence mode. Its Goal is a
`ComposerBannerStack` item from `goalBannerItem` (`apps/web/src/components/chat/ThreadActivityBanners.tsx:101`,
used at `useThreadLifecycle.tsx:611`), the pattern GOAT 2 web lifted. GOAT 1 mobile has no composer
status banners. So the Goal surface on each platform is the reference.

## Plan

| Layer | Change |
|---|---|
| Core / contracts | None. Eligibility, scope keys, 15 s deadline and command paths stay in `useThreadPersistence` (web and mobile). |
| Web UI | New `apps/web/src/composer/PersistenceComposerBanner.tsx` draws the status with `ComposerBanner` Attachment/Root/Row/Icon/Content/Actions and ghost `Button size="xs"`, the Goal item's primitives. `ThreadPersistence.tsx` builds it. `ThreadColumn.tsx` passes it into `bannerDock` through the stack's attached slot (`attachedAbove`, beside the queued messages), so it is always visible and never folds behind the stack peek with Goal or urgent notices. The old floating row and its `focus.css` rules go. |
| Mobile UI | `ComposerStatusBanners.tsx` gets a `persistence` model and draws `ComposerPersistenceBanner` with `ComposerGoalBanner`'s card, an `infinity` symbol (Android map in `AppSymbol.tsx`), semibold heading and text actions. `useThreadPersistence.tsx` returns the model; `ThreadDetailScreen.tsx` passes it, keeping draft-mode visibility and the subagent exclusion. |
| Tests | Web `planMode.component.test.tsx` asserts the banner sits in the composer banner dock and that Goal plus persistence keeps Stop visible; e2e `persistence-mode.spec.ts` asserts the dock placement in both themes. Mobile `ComposerStatusBanners.test.tsx` and `ThreadDetailScreen.parity.test.tsx` cover order, controls and the absent banner when off. |

Placement order on web: [stack peek] [persistence] [queued messages] [front notice such as Goal] [composer].
Mobile order: background work, Goal, persistence, tasks.

