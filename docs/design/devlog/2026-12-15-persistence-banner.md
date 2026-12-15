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
| Mobile | `ComposerStatusBanners.tsx` draws `ComposerPersistenceBanner` in `ComposerGoalBanner`'s card, with a monochrome `infinity` symbol (`pause` while paused; Android map in `AppSymbol.tsx`), a semibold title and text actions with 48 pt targets. `useThreadPersistence.tsx` returns a model; `ThreadDetailScreen.tsx` passes it, keeping the draft-mode status and the provider subagent exclusion. |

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

Results on the isolated UI branch before integration:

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

## Integration on `3508f97212c`

The earlier mobile button measured 42 pt high on the simulator. The app resolves a rem to 14 logical pixels. The integrated card and actions reserve 48 logical pixels without negative margins. The pending model omits its callback. The tests cover the actual button classes, action dispatch and loss of command availability. Final local web checks ran 87 unit tests and three browser scenarios. Both mobile banner suites passed 22 tests.

The paired harness now accepts `--open-thread persistence`. It selects only Replay and a local protocol fixture with an empty Codex home. `--no-seed`, `--live-turn` and `--live-model` are rejected for this scene. The first smoke showed why an unimplemented Goal read blocks pause. A confirmed empty Goal response lets the real engine verify eligibility. With `--platform none` the harness verified a running turn, a confirmed interruption, resume with a fresh run, rejection of the old run and a normal stop without a resume marker. The host checks and the Pause command have no production exceptions. All 33 harness tests passed.

The PR contains the paired simulator proof on the submitted commit. NOT RUN: live provider, physical phone, Android emulator, packaged desktop or distribution.

## Web first frame

On `9471ba6181d`, the threads view with a terminal drawer was 2,960,473 bytes gzipped. The existing
limit is 2,960,000. Passing the action elements straight into a banner builder removed the intermediate
action records and a component boundary. The same production build measured 2,959,773 bytes. Neither
the size limit nor when the controls are available changed. The 15 bundle checks, 99 web tests and
three browser scenarios passed. Both light-theme running screenshots were byte-identical to the prior
render. The separate mobile file sharing case passed in isolation and with the banner tests.

## CI follow-up

The web shard on `2a177a7a335` finished 2,849 tests, then an unmounted Bot copy button called
React after the test window had closed. The same job also covers message and table copy. GOAT 1
`bd37d35b333` cleans up a successful copy in `apps/web/src/hooks/useCopyToClipboard.ts:288–294`.
In GOAT 2 a pending clipboard operation can finish after cleanup. The feedback now uses the same
subscription-scoped deadline as the composer, with the latest copy taking precedence.

Three new checks reproduced a leftover timer, a timer created after unmount and an obsolete failure
replacing a newer success. A fourth checks denial followed by retry. The remote mention test also
reproduced a missing menu item at its fixed 30 ms sample. It now waits for the exact machine and
thread row to appear before clicking. All 20 targeted tests passed with the original wire, ownership
and chip assertions. The final production first frame including a terminal drawer was 2,958,969 bytes
gzipped.
