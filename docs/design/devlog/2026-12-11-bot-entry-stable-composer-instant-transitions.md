# 2026-12-11 Bot entry: stable composer, instant bot switch, compositor-only micro-motion

Lane: bot entry / stable composer / instant view switch / hover, toast and view motion (web TS/CSS + mobile TS).
Base: `origin/goat2` @ `23d6cb34ca1`. Branch: `goat/431b9414`.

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
| Motion (web) | `motion/motion.css`: view enter (opacity), hover card enter (opacity + transform), delayed calm skeleton fade; reduced motion = none. Toast adaptation: transform/opacity only, 180 ms, no height transition | browser: running animations' keyframes only touch opacity/transform; toast transition properties and durations; in-app reduced motion stops them |
| Mobile | session `canType` (typing open while connecting/confirming; refusals still lock); pane `editable={canType}`, Send still gated by `canSend`; attachment fade honours reduced motion | vitest: composer editable and draft kept while connecting, Send disabled until ready |
| Copy | one loading label for the transcript skeleton, 9 locales | `pnpm check:i18n` |

Out of scope (other lanes): `apps/web/src/artifacts/`, `BotLibrary.tsx`, `Workspace.tsx:240-243`, `ChatMarkdown.tsx`,
mobile `MobileBotLiveStatusFooter`, `MobileBotActiveWorkPill`, `GoatBotConnectionSweep`.

