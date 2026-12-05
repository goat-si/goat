# goat2_ts_overlay_scrollbars: scrollbars show on hover or while scrolling

Owner request 2026-12-05 17:43 KST: the thread list in the left sidebar wore a permanent grey scrollbar (thumb and light
track). Owner clarification the same day: the scope is exactly that visible bar. Wherever the app shows it, hide it at
rest and show it only while the pointer is over that scroll area or while it scrolls. Areas that scroll with no visible
bar stay exactly as they are, and scrolling itself does not change, only the visibility of the existing bar. TS only.

## What GOAT 1 does (`916b5ccc1b2`)

GOAT 1 does not behave this way globally, so GOAT 2 does not copy it here:

- `apps/web/src/index.css:2168-2191` gives every element a 6px `::-webkit-scrollbar` with an always-painted thumb.
  In GOAT 2 that rule is scoped to the descendants of `[data-v1]` boundaries (timeline, right panel, dialogs, ...).
- `index.css:2193-2203` `@utility scrollbar-on-hover` hides the thumb until hover or focus inside, for a few small
  lists only (`ThreadRelationshipsControl.tsx:139`). Its comment records that Chromium does not repaint
  `::-webkit-scrollbar-thumb` when only `:hover` changes. Left as it is.
- `components/ui/scroll-area.tsx:96` (Base UI ScrollArea) already shows its own drawn bar on hover or scroll. Left as
  it is.

## The bars the app draws today (probed on origin/goat2 before the slice)

| Where | Drawn by | Gutter |
|---|---|---|
| Thread list (the LegendList is itself a `[data-v1]` boundary), bot roster, bot overview, other GOAT 2 scroll areas | the platform scrollbar (15px with arrows on Linux/Windows, the grey rounded bar with a light track on macOS when scroll bars always show) | 15px |
| Thread timeline and every other scroll area inside a `[data-v1]` boundary | GOAT 1's 6px `::-webkit-scrollbar` | 6px (12px in the timeline, `scrollbar-gutter: stable both-edges`) |
| GOAT 1 chat code blocks (`.chat-markdown pre`, `index.css:2545-2554`) | thin standard bar in GOAT 1's colour | thin |
| Terminal (`terminal/ghostty/surface.ts:482-492`) | an element drawn over the canvas | none |
| Base UI ScrollArea viewports, the rail nav, the browser device toolbar | no visible bar (`scrollbar-width: none`) | 0 |

## What GOAT 2 does now

`apps/web/src/shell/overlayScrollbars.ts` (installed once in `main.tsx`) marks scroll containers:
`data-goat2-scroll-hover` on every scroll container that holds the pointer, `data-goat2-scrolling` on the element that
scrolled until 800 ms after its last scroll event (wheel, trackpad, thumb drag, keyboard, `scrollIntoView`). The bar
shows while either mark is there. Attributes rather than `:hover`: only scroll containers change style, and GOAT 1's
WebKit thumb repaints on an attribute change. Overflow is read from computed style (no layout) and read again after
the element's class or style changes.

`apps/web/src/app.css` ("Scrollbars show on hover or while scrolling" block) hides each kind of bar its own way, so
the bar that comes back is the same one:

- Platform bars: `scrollbar-color: transparent transparent` at rest, `auto` while marked. Width and gutter never
  change. In `@layer base`, so every explicit choice still wins.
- GOAT 1's 6px bars: only `::-webkit-scrollbar-thumb` turns transparent at rest. `scrollbar-color` is inherited, and any
  value other than `auto` switches the WebKit rules off, so `[data-v1]` subtrees and the shadow-DOM views
  (`diffs-container`, `file-tree-container`, which already show their bars on hover only) are held at `auto`.
- Code blocks: GOAT 1's colour turns transparent at rest and comes back unchanged.
- GOAT 1's `scrollbar-on-hover` lists already hide their bar until hover or focus inside; while they scroll they now
  also show it, in the colour the utility uses on hover (an unlayered rule, so it beats the utility).
- Terminal: its scrollbar element is hidden until the pointer is over the terminal, its scrollback keys scroll it
  (Shift+PageUp/PageDown, Shift+primary modifier+Home/End, `surface.ts:1014-1036`; the terminal redraws its canvas
  without a scroll event, so the controller marks the terminal's mount on those keys) or the scrollbar has keyboard
  focus.
- The rail nav, hidden only through `::-webkit-scrollbar { display: none }`, also gets `scrollbar-width: none`
  (same result), because a set `scrollbar-color` makes Chromium ignore the WebKit rule.

No fade: neither a platform bar's `auto` nor a WebKit thumb can be animated, and the owner asked for the existing bar
unchanged. It disappears 800 ms after the last scroll (about as long as macOS waits). No lifted v1 file changes
(`v1-lift.py --check` passes).

The first landing (8a165ceda60) set `scrollbar-width: thin` and a GOAT 2 thumb colour everywhere, with a fade. That
changed bar widths and looks and could reveal bars hidden only through WebKit rules. The owner's clarification replaced
it with the version above.

## Limits

- macOS with "Show scroll bars: Automatically/When scrolling": the system overlay bar already shows only while
  scrolling, and Chromium draws it as before. Not checked on a Mac in this lane (Linux host).
- Scrolling inside a shadow root (diff and file-tree views) does not reach the document's scroll listener; those views
  keep their own hover-only bars.
- The terminal's bar shows for its scrollback keys even in the alternate screen, where those keys go to the program
  and nothing scrolls; the bar is hidden there anyway while there is no scrollback.
- Overflow that changes through an ancestor's class or a media query is noticed the next time that element's own class
  or style changes; until then the area may not show its bar on hover (scrolling still shows it).

## Tests

- `apps/web/e2e/overlay-scrollbars.spec.ts` (Playwright, dev web build, Playwright's `--hide-scrollbars` default
  dropped) reads the pixels Chromium paints in scrollbar gutters. On the thread list (platform bar) and the thread
  timeline (GOAT 1's 6px bar), it checks: no bar at rest, a bar on hover, hidden when the pointer leaves, a bar after
  a scroll with the pointer elsewhere, hidden no sooner than 700 ms later, no width change. Shown, the gutter's pixels
  equal those of the same page with this slice's rules deleted from the live stylesheets. On three screens every
  overflowing scroll area keeps the gutter it has without the slice. The landed first version fails the pixel check
  (differences of 30 and 38); this version passes.
- `apps/web/src/shell/overlayScrollbars.browser.test.ts` (Vitest browser, Chromium): computed `scrollbar-color` at rest,
  on hover and after a keyboard PageDown, width untouched, nested containers, the hide delay, continuous scrolling,
  `[data-v1]`/shadow hosts/`scrollbar-width: none` left alone, late overflow changes, uninstall, the terminal's
  scrollback keys, a `scrollbar-on-hover` list scrolled with the pointer elsewhere (the last two red before review
  round 1's fixes).
