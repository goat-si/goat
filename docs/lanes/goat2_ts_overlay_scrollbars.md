# goat2_ts_overlay_scrollbars: scrollbars show on hover or while scrolling, then fade

Owner request 2026-12-05 17:43 KST: the thread list in the left sidebar wore a permanent grey scrollbar track and thumb.
Scrollbars across the app should stay hidden and show only while the pointer is over that scroll area or while it
scrolls, then fade out shortly after, like macOS overlay scrollbars. TS only.

## What GOAT 1 does (`916b5ccc1b2`)

GOAT 1 does not behave this way globally, so GOAT 2 does not copy it here:

- `apps/web/src/index.css:2168-2191` gives every element a 6px `::-webkit-scrollbar` with an always-painted thumb
  (`--app-scrollbar-thumb`, `index.css:115` light `rgb(217 217 217)`, `:170` dark `rgb(255 255 255 / 36%)`). That
  is the bar the owner saw; in GOAT 2 the v1 rule is scoped to `[data-v1]`, and the thread list (LegendList) showed the
  platform's default bar instead, which is wider and has arrows on Linux and Windows.
- `index.css:2193-2203` `@utility scrollbar-on-hover` hides the thumb until hover or focus inside, for a few small
  lists only (`ThreadRelationshipsControl.tsx:139`). It uses `scrollbar-width`/`scrollbar-color` because Chromium does
  not repaint `::-webkit-scrollbar-thumb` when only `:hover` changes.
- `components/ui/scroll-area.tsx:96` (Base UI ScrollArea) already shows its own drawn scrollbar on hover or scroll
  (`data-hovering`/`data-scrolling`, 100 ms in, fade after a 300 ms delay). Unchanged in GOAT 2.

## What GOAT 2 does now

One shared style in `apps/web/src/app.css` (the GOAT 2 global stylesheet, "Overlay scrollbars" block) and one
document-level controller, `apps/web/src/shell/overlayScrollbars.ts`, installed once in `main.tsx`. No lifted v1 file
changes (`v1-lift.py --check` passes).

- Every element (iframes excluded, as in GOAT 1) gets `scrollbar-width: thin` and
  `scrollbar-color: var(--goat2-scrollbar-thumb) transparent`. The thumb colour is a registered property
  (`@property --goat2-scrollbar-thumb`, transparent at rest) so it can fade.
- Shown while the element is `:hover` or carries `data-goat2-scrolling`. The controller listens for `scroll` on the
  document (capture, passive), sets `data-goat2-scrolling` on the element that scrolled and removes it 800 ms after its
  last scroll event (`SCROLLBAR_HIDE_DELAY_MS`). So wheel, trackpad, thumb drags, keyboard scrolling and
  `scrollIntoView` all show it, even with the pointer elsewhere.
- Fade: 100 ms in, 300 ms out (`ease-out`), only on scroll containers. The controller marks them with
  `data-goat2-scroll-area` the first time the pointer enters them (computed overflow `auto`/`scroll`, read once per
  element, no layout) or they scroll, so no other element's `transition` list changes. `prefers-reduced-motion` and
  GOAT 2's own reduced-motion setting turn the fade off.
- No layout shift: the track is transparent and the gutter has the same width at rest and when shown (the e2e test
  compares `clientWidth`). On macOS with overlay scrollbars the system takes no gutter at all.
- Colours are GOAT 1's `--app-scrollbar-thumb` values, as `--goat2-scrollbar-thumb-shown` in `:root` / `html.dark`.
  GOAT 1 has no high-contrast thumb; GOAT 2's high-contrast modes use `#8F8F8F` (light, GOAT 2's high-contrast
  strong border) and `rgb(255 255 255 / 60%)` (dark) so the shown thumb stands at least 3:1 against the canvas.
- Everything is in `@layer base`, so explicit choices still win: `scrollbar-width: none` (Base UI viewports, the
  browser device toolbar, the rail nav, which now also sets it because Chromium ignores `::-webkit-scrollbar` once the
  standard properties apply), Tailwind utilities, inline styles.
- Overrides from the GOAT 2 side for GOAT 1 surfaces: chat code blocks (`.chat-markdown pre`, `index.css:2545-2554`)
  keep their own thumb colour but follow the same show/hide; `scrollbar-on-hover` lists also show while keyboard focus
  is inside, as in GOAT 1, and now fade and show while scrolling; the terminal's drawn scrollbar
  (`terminal/ghostty/surface.ts:482-492`) is hidden until the pointer is over the terminal or the scrollbar has keyboard
  focus.
- Shadow-DOM views (`diffs-container` from @pierre/diffs, `file-tree-container` from @pierre/trees) already show their
  scrollbars on hover only; their hosts get `scrollbar-color: auto` so the inherited colour does not switch off their
  `::-webkit-scrollbar` rules.
- Engines without the standard properties (Safari before 18.2, Chromium before 121) get the same show/hide through
  `::-webkit-scrollbar-thumb` in an `@supports not (scrollbar-color: auto)` block.

Choices made without an owner decision (platform convention): 800 ms hide delay and a 300 ms fade, close to macOS
overlay scrollbars; `thin` width (Chromium's thin scrollbar, wider than GOAT 1's 6px webkit bar on Linux/Windows: the
standard properties cannot set a pixel width); thumb colours from GOAT 1. GOAT 1's scroll-fade masks keep a 6px
unmasked lane (`--app-scrollbar-width`), so the leftmost few pixels of a thin Chromium thumb fade with the content at
the very top and bottom of those lists.

## Limits

- macOS with "Show scroll bars: Automatically/When scrolling": Chromium draws the system overlay scrollbar, which shows
  while scrolling and fades by itself; whether it also follows `scrollbar-color` on hover is Chromium's choice. Not
  checked on a Mac in this lane (Linux host).
- Scrolling inside a shadow root (diff and file-tree views) does not reach the document's scroll listener; those views
  keep their own hover-only scrollbars.
- The terminal scrolls its canvas without scroll events, so its scrollbar shows on hover and focus, not on keyboard
  scrollback alone.

## Tests

- `apps/web/e2e/overlay-scrollbars.spec.ts` (Playwright, dev web build, `?fake=many-threads`): reads the pixels Chromium
  paints in the thread list's scrollbar gutter (with Playwright's `--hide-scrollbars` default dropped): no thumb at rest,
  thumb on hover, hidden when the pointer leaves, thumb after a scroll with the pointer elsewhere, hidden again no sooner
  than 700 ms later, `clientWidth` unchanged. It failed on origin/goat2 (gutter contrast 113 at rest) and passes now.
- `apps/web/src/shell/overlayScrollbars.browser.test.ts` (Vitest browser, Chromium): the computed `scrollbar-color`
  at rest, on hover and after a keyboard PageDown; the hide delay; continuous scrolling keeps it; `scrollbar-width:
  none` and shadow hosts are left alone; uninstall removes listeners and marks.
