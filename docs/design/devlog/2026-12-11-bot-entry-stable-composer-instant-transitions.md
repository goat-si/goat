# 2026-12-11 Bot entry: stable composer, instant bot switch, compositor-only micro-motion

Lane: bot entry / stable composer / instant view switch / hover, toast and view motion (web TS/CSS + mobile TS).
Base: `origin/goat2` @ `23d6cb34ca1` (merged up to `074a447b402`). Branch: `goat/431b9414`.

## Problem

1. Clicking a bot (sidebar, rail, palette, chat tab) can leave the old screen up for seconds before the new bot shows.
2. On bot entry the composer must stay put (0px vertical shift) and accept typing while the bot's history, banners and
   status hydrate.
3. Hover preview cards, toasts and bot/sub-view switches should use short compositor-only motion (transform, opacity)
   and drop motion entirely under reduced motion.

## Root cause (forensic, path:line at base)

- Web, switch lag: a bot click writes the UI store synchronously (`ui-state/uiState.ts:166-187`, read through
  `useSyncExternalStore` at `:209-212`). `Workspace.tsx` then remounts `BotChat` keyed by bot/tab
  (`Workspace.tsx:573`) and `BotInspector` keyed by bot (`Workspace.tsx:527`) inside that same urgent render. The
  remount projects every loaded history line and builds timeline rows (`v1/seam/goat2/timeline/V1ThreadTimeline.tsx:380-385`,
  `v1/components/chat/MessagesTimeline.tsx:685-708`) and runs the list's layout effects before paint. The cost scales
  with the bot's loaded history and tasks, so a long-lived bot blocks the frame: nothing (not even the sidebar
  highlight) paints until the whole new chat has rendered. A store update read through `useSyncExternalStore` can
  never be a transition, so wrapping the click in `startTransition` does not help.
- Web, composer: the composer column stacks upward from a bottom-pinned editor (`paper/parts/2R-1.tsx:557-566`,
  `v1/seam/goat2/composer/V1ThreadComposer.tsx:442-566`); history hydration alone does not move the editor (browser
  probe at base: editor 517-539 px through mount, replay, caught-up and settle). The real risk is the switch path above:
  the composer only exists once the full chat has rendered.
- Mobile, typing during load: the bot composer is `editable={canSend}`
  (`apps/mobile/src/features/goat-bot/GoatBotComposerPane.tsx:297`), and `canSend` needs home prefs loaded, the
  transport connected and the bot confirmed (`useMobileGoatBotSession.ts:914-929`). While the bot connects and
  hydrates the person cannot type at all.
- Mobile, navigation hold: adaptive-layout detail selection runs through a deferral that holds all navigation while a
  new-task branch checkout runs (`features/layout/AdaptiveWorkspaceLayout.tsx:464`,
  `features/layout/deferred-navigation.ts`). That is a deliberate safety barrier for the checkout's failure path and is
  left as is; it only holds while a checkout is pending.
- Motion: toasts animate the stack for 500 ms and transition `height` (`v1/components/ui/toast.tsx:614`); the
  sidebar hover preview card appears with no motion at all (`v1/seam/goat2/preview/ThreadHoverPreviewCard.tsx:268-290`).

## Plan

| Layer | Change | Proof |
|---|---|---|
| Core (web) | `bot-home/deferredMount.tsx`: `useDeferredMount()` (`useDeferredValue(true, false)`) and `DeferredMount` render a light shell on the urgent frame and the heavy subtree in a background, interruptible render | browser: first commit after a bot click shows the new bot's selection, its live composer and a pending transcript; the timeline arrives after |
| Bot chat (web) | `BotChat` defers only the timeline (transcript skeleton in the same flex slot); the composer renders on the first frame, so typing starts at once | browser: composer rect identical (0 px) from first frame through history, caught-up and settle; focus and typed draft survive |
| Inspector (web) | `Workspace` wraps `BotInspector` in `DeferredMount` with a panel skeleton | same click test |
| Motion (web) | `motion/microMotion.css`: view enter (opacity), hover card enter (opacity + transform), delayed calm skeleton fade; reduced motion = none. Toast adaptation: transform/opacity only, 180 ms, no height transition | browser: running animations' keyframes only touch opacity/transform; toast transition properties and durations; in-app reduced motion stops them |
| Mobile | session `canType` (typing open while connecting/confirming; refusals still lock); pane `editable={canType}`, Send still gated by `canSend`; attachment fade honours reduced motion | vitest: composer editable and draft kept while connecting, Send disabled until ready |
| Copy | one loading label for the transcript skeleton, 9 locales | `pnpm check:i18n` |

Out of scope (other lanes): `apps/web/src/artifacts/`, `BotLibrary.tsx`, `Workspace.tsx:240-243`, `ChatMarkdown.tsx`,
mobile `MobileBotLiveStatusFooter`, `MobileBotActiveWorkPill`, `GoatBotConnectionSweep`.


## Decisions after review

- Plan audit (round 1) and code review (round 2), Terra high: both FAIL on P1s, all fixed with tests that failed
  before the fix.
  - Mobile early typing opens only while the draft has no destination yet (`useGoatBotDraftOwnerState`
    `destinationKnown`); the selected chat is part of draft ownership, so a chat picked while the bot still connects
    never adopts text typed in another chat; after a destination is known, a reconnect gap keeps the editor locked.
  - Open Work keeps a bot-scoped request in `Workspace` that `BotInspector` consumes when its Tasks section commits
    (no frame budget); leaving the bot cancels it.
- The new motion lives in `apps/web/src/motion/microMotion.css`, apart from `motion.css`, so screens that need only
  these rules never pull in the streaming and media choreography.
- Toast: `apps/web/src/components/ui/toast.tsx` becomes an adapted lift (`scripts/v1-lift.d/providers.txt`), motion
  only: stack transform/opacity 180 ms with no height transition, content and anchored toast 150 ms, reduced motion off.

## Verification (head of this branch)

RED on base, GREEN after (browser, Chromium via vitest):

- `apps/web/src/bot-home/BotSwitchInstant.browser.test.tsx`: first commit after a bot click already shows the new
  selection and its live composer with the transcript and inspector pending (base: the first commit held the whole
  timeline and inspector); Open Work scrolls Tasks after a deferred inspector that takes >500 ms (base: never).
- `apps/web/src/bot-home/BotEntryStableComposer.browser.test.tsx`: composer present in the first commit with the
  transcript pending; editor and surface boxes identical (0 px) through history replay and caught-up; focus and typed
  draft kept.
- `apps/web/src/v1/seam/goat2/motion/microMotion.browser.test.tsx`: hover card, view and placeholder animations touch
  only opacity/transform, <=180 ms, one-shot; toast transitions transform/opacity only, <=180 ms; nothing runs while
  hidden or under the in-app reduced-motion setting (base: no hover-card motion, toast transitioned height for 500 ms).
- `apps/mobile/src/features/goat-bot/GoatBotScreen.typeWhileLoading.test.tsx`: typing while connecting with Send
  disabled; refusal locks; reconnect keeps the editor locked and the draft; another chat never adopts the text.

Repo gates: `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm check:parity`,
`python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts`, web unit suite, mobile goat-bot suite,
touched web browser suites (results in the PR).

Known, not from this branch: `apps/web/src/v1/seam/goat2/perf/threadsScreenSurfaces.browser.test.tsx` fails on a
pristine `origin/goat2` (`074a447b402`) in 2 of 3 runs with the same `goat-word-reveal` hidden-animation assertion;
`apps/mobile/src/features/goat-bot/goatBotPreferences.test.ts` fails at collection (`@effect/vitest` import) and
imports nothing this branch touches.

## Follow-ups (evidence, not in this slice)

- `v1/seam/goat2/timeline/V1ThreadTimeline.tsx` keeps its line decode cache per component instance, so switching back
  to a bot re-decodes its loaded lines; a bounded cache keyed by thread would make a return visit near free.
- `app/BotChat.tsx` selects the whole `cards` map, so any card change re-renders the open bot chat.
- `bot-home/Face.tsx` scans every card for workers on each store notify (shallow-equal result, so no re-render).
- Mobile: `packages/v1/client-runtime/src/goatBot/sendQueue.ts` serializes sends across bots.

NOT RUN: Windows and Linux desktop builds; Android emulator.

