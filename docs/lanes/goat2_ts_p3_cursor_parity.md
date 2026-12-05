# goat2_ts_p3_cursor_parity: one agent cursor on every surface (Part 3 done condition #2)

Done condition: one screen_run cell that drives a browser tab and a Mac app shows the same agent cursor (shape, size,
colour, label, motion: eased movement, click ring, idle dim) in the browser preview and over the app, like GOAT 1.
Audit 2026-12-05 at origin/goat2 41ecd20ce71: PARTIAL. GOAT 1 reference: 916b5ccc1b2 (all v1 refs below are at it).

## What GOAT 1 draws

GOAT 1 has two cursor drawings and one motion:

- **Web mark** (browser preview, and the app picture card): `apps/web/src/components/preview/AgentBrowserCursor.tsx:61-111`.
  Solar Linear "cursor" glyph (`solar.generated.ts:65`), 20 px (`size-5`), moved -2 px (`-translate-x-0.5`), fill
  `--background`, stroke `--primary` (= `--foreground`, `index.css:1402`), `drop-shadow-sm`. Think halo: 16 px dot,
  `primary/25`, opacity 0.1 -> 0.45, scale 0.8 -> 1.12, 1200 ms x 4 (`useAgentCursorMotion.ts:86-102`). Opacity: 1
  active, 0.35 resting, 0.18 while a person drives (`agentBrowserCursorLogic.ts:3-6`), no transition. No name label. A
  click from an old (stateless) report shows a static 16 px dot for 700 ms; a click with cursor state shows nothing
  (`AgentBrowserCursor.tsx:12,74-78,102-107`). The app picture card draws this same mark over the window's live frame
  (`PreviewSessionThumbnail.tsx:262-268,293-337`: "drawn over its live picture like the helper draws it on screen, with the
  browser's cursor mark"), placed in fractional pixels (`:309`).
- **Helper arrow** (the macOS overlay on screen): `apps/desktop/native/computer-use-helper/Overlay.swift:132-154`.
  Polygon (0,0) (0,22) (6,16) (15,17) with the tip on the point, fill sRGB (0.27, 0.52, 1.0) = #4585FF, white 2 px
  stroke, shadow black 0.3 radius 2 (CALayer default 3 pt drop). Think ring: 24 px circle, 2 px stroke #4585FF at 0.55,
  layer opacity 0.15 -> 0.55, 0.6 s autoreversed x 4. Window glow: rounded rect, 4 px at 0.9 while moving or acting,
  2 px at 0.45 otherwise (`:24-31,195`). Hidden 2 s after a resting show (`OverlayOrder.swift:156-167`).
- **Motion** (both): minimum-jerk glide 10t^3 - 15t^4 + 6t^5 over clamp(150 + 75 log2(1 + d/16), 150, 450) ms, 21
  samples played linearly, nothing under 4 px; a move during a glide retargets with a critically damped spring (omega
  18 = stiffness 324, damping 36, mass 1) for 600 ms; reduced motion: no glide, opacity 0.3 -> 1 over 100 ms
  (`cursorMotion.ts:13-66`, `Overlay.swift:273-306`). The helper glides only for moving or acting shows
  (`Overlay.swift:200`), from the presentation position at rest velocity.
  **The web mark never actually glides**: `motion.current` is only set after an animation and an animation needs a
  previous `motion.current` (`useAgentCursorMotion.ts:48-82`), so every web move jumps. The eased movement GOAT 1
  users saw was the helper's.
- **Recording click ring**: `apps/web/src/browser/recordingCompositor.ts:157-183`: ring radius 20 -> 30 px over 600 ms,
  linear, opacity 0.9 -> 0, 2 px stroke, fill at 0.15.

## Choice (no owner decision; recorded here)

The done condition asks for one look on both surfaces, and GOAT 1 had two. The shared model takes the **helper's arrow,
colour, glide, retarget and think ring**, because (a) GOAT 1's own app picture says it draws the cursor "like the helper
draws it on screen", (b) the eased movement GOAT 1 showed was the helper's (the web mark never glided), (c) GOAT 2's
native helper already draws exactly that arrow (goat2_cua_helper_parity, `Overlay.swift` "v1 cursor arrow"), so the
browser preview, the app card and the screen overlay match with no Swift change for shape, colour or motion. It keeps
the **web mark's dims** (0.35 resting, 0.18 under a person, no fade) and takes the **recording click ring** for clicks.
The **name pill** is GOAT 2's native pill (GOAT 1 had no cursor label; GOAT 2's `cursorNameLabel` setting draws one in
the helper). This replaces the goat-cu look of PRD part3/cursor (black arrow, signature arc, lean, float, ambient halo)
per the 2026-12-05 owner brief ("motion constants matching GOAT 1").

All values live in `packages/agent-cursor/src/cursorSpec.json`; `glide.ts` is v1 `cursorMotion.ts` reading them.

## Differences found (GOAT 2 at 41ecd20ce71 vs GOAT 1) and what this lane did

| # | Item | GOAT 2 before | GOAT 1 | Now |
|---|---|---|---|---|
| 1 | Shape | goat-cu arrow `M4 2 L4 21 L9 16 L17 16.8 Z`, 20 px in a 24 box | helper polygon 15 x 22 (`Overlay.swift:132-137`) | helper polygon, tip on point (DOM and canvas) |
| 2 | Colour | #0D0D0D fill, white 1.5 px | #4585FF, white 2 px, miter (`:139-141`) | same; #0169CC while needsYou (GOAT 2 native) |
| 3 | Shadow | 0 1px 2px 0.30 | black 0.3, radius 2, 3 pt drop (`:142-145`) | drop-shadow(0 3px 4px rgba(0,0,0,0.3)) |
| 4 | Glide | goat-cu signature arc, own duration | minimum jerk, 150-450 ms Fitts, 21 keys (`:286-297`) | same (`glide.ts`) |
| 5 | Retarget | replanned arc from current heading | 600 ms spring, omega 18, from rest (`:276-284`) | same |
| 6 | Glide phases | every phase | moving/acting only (`:200`) | same |
| 7 | Lean | rotates up to 15 deg on the path | none | removed (`lean.ts` deleted) |
| 8 | Idle | 4 s float, parks at 10 s; 0.35 resting with 150 ms fade | 0.35 resting, no fade (web) | 0.35 at once, no float |
| 9 | Ambient halo | 28 px radial glow while active | none | removed |
| 10 | Think | 16 px filled dot, scale + opacity, 1200 ms x 4 | helper 24 px ring 0.15 <-> 0.55, 1.2 s x 4 (`:148-154,209-216`) | helper ring |
| 11 | Click | 16 px filled ripple 0.6 -> 2.2, CSS ease-out | recording ring 20 -> 30 px, 0.9 -> 0, linear (`recordingCompositor.ts:157-183`) | recording ring, once per click, not under reduced motion |
| 12 | Reduced motion | body 0 -> 1, 100 ms | 0.3 -> 1, 100 ms, also on first show (`:300-305`) | same, on a child so a dim mark never brightens |
| 13 | Label | 20 px pill, radius 10, #0D0D0D, 11.5/500, blue dot when needsYou | none (native GOAT 2: 11/600 white on black 0.82, radius 7, 1 px white 0.24 border, 14 px right / 20 px below, 36-180 px, ellipsis) | native pill; waiting blue background while needsYou |
| 14 | Window border (browser) | #0D0D0D, 2 px, 0.35/0.15 | helper glow #4585FF 4 px 0.9 moving/acting, 2 px 0.45 otherwise (`:28-31`) | same colours, widths and opacities (inset; the viewport has no outside) |
| 15 | App picture card | no cursor at all | the mark over the live frame (`PreviewSessionThumbnail.tsx:262-268,293-337`) | `AppPictureAgentCursor` draws the shared cursor over the live frame, fractional box |
| 16 | Recording canvas | goat-cu arrow/ripple; person press = goat-cu ripple | ring for presses (`recordingCompositor.ts:157-183`) | helper arrow, ring for agent clicks and person presses (`paintClickRing`) |

Kept as GOAT 1 had it, on purpose:

- The helper hides its cursor 2 s after a resting show (`OverlayOrder.swift:156-167`); the web mark stays at 0.35. GOAT 2
  keeps both (native helper unchanged, TS surfaces stay dim).
- A person's input hides the native cursor (host) and dims the browser one to 0.18 (`cursorSpec.humanInput`).
- The app card picks the visible app cursor of the card's own run (needsYou first, then newest owner generation and
  sequence; a card without its run draws none) and draws it only when the thread has one live app card, counted before
  any card is dismissed: the host's app cursor names a window (`window:<id>`), not the card's app, so with two live app
  cards of one thread neither draws a cursor rather than risk the wrong window. GOAT 1 paired frames and cursor by
  window id (`PreviewSessionThumbnail.tsx:190-205`); GOAT 2's frames carry no window id or cursor, so exact pairing
  needs a host field (`PreviewFrameEvent.windowId` or the cursor on the frame), a Rust/contracts follow-up.

## Native overlay spec (sent to the CUA helper lane, thr_41b478b9ddbf42618bf779ab91577ab8)

Shape, colour, shadow, glide, retarget, reduced-motion fade, think ring, label pill and border already match. Two
changes make the helper draw what the TS surfaces draw:

1. **Resting dim.** On a show with `phase == "resting"` (and not needsYou), set `cursorLayer.opacity = 0.35` with
   actions disabled (no fade); every other visible phase 1.0. The 2 s idle hide stays. Reduced-motion fade goes
   0.3 -> the layer's opacity (already so). Source: v1 `agentBrowserCursorLogic.ts:3-6`.
2. **Click ring.** On each show whose phase is `acting` and whose owner identity or sequence is new, unless reduced
   motion: add a ring layer at the tip, circle radius 20 pt, 2 pt stroke in the arrow's current fill (#4585FF, #0169CC
   while needsYou), fill the same colour at alpha 0.15; animate `transform.scale` 1 -> 1.5 and `opacity` 0.9 -> 0 over
   0.6 s, linear, then remove it. Below the arrow, above the think ring. Source: v1 `recordingCompositor.ts:157-183`.

## Verification

- `packages/agent-cursor`: red first (12 of 15 new DOM tests failed on the goat-cu cursor), now 32/32 incl. motion
  timing on a fake `performance.now` clock: glide durations, minimum-jerk samples, spring retarget from the in-flight
  position, reduced-motion fade, think and click rings, label pill, canvas painter.
- `apps/web` `CursorParity.browser.test.tsx` (Chromium, fake host, real `BrowserAgentCursorOverlay` and real agent card
  stack with a live app frame): 3/3 red on the base, green now. It compares the painted arrow, size, colours and pill
  on both surfaces, and steps the running animations by hand (glide at 1/4, click ring at 300 ms, think ring at 600
  ms, resting dim).
- Screenshots (before/after, both surfaces): published with the lane report.

