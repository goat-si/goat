# Bot motion

Status: 2026-11-29, owner FACE FINAL (PRD goat2-design b794ff3, "얼굴 결정 최종"). Every bot face, the GOAT bot's
included, is drawn and moved by GOAT 1's face engine, lifted verbatim from goat-si/goat 916b5ccc1b2:

- `packages/client-runtime/src/goatBot/face.ts`: the states and how a bot's activity maps to one (`goatBotFace`),
  with the hold that keeps a state on screen long enough to read (`FACE_HOLD_MS` 1.2s, `faceHoldStep`).
- `packages/client-runtime/src/goatBot/faceHead.ts`: the GOAT head (`GOAT_BOT_HEAD_PATH`, its two short horns part of
  the silhouette), the eye drawing per state (`HEAD_ART`) and the sleep 'z'.
- `packages/client-runtime/src/goatBot/faceMotion.ts`: the eye keyframes and the rule that one face per page moves.
- `apps/web/src/components/goatBot/GoatBotFace.tsx`: a head layer that never moves and an eyes layer that does.

The lifted files live in `apps/web/src/` (the `lifted` list of `apps/web/v1-lift-manifest.json`); GOAT 2's wiring is `apps/web/src/face/` (see
docs/PROVENANCE.md). The live reference built with exactly this engine is the PRD's motion page (goat2-design
`motion/index.html`). `docs/motion/playground.html` shows the earlier engine and is kept only as history.

## Faces

- The GOAT bot (role main) draws v1's GOAT head: foreground at 82%, eyes in the background colour (v1 index.css:295-299).
- A member bot draws its own body from `@goat2/bot-face` (12 shapes, 11 colours) in the same 20-unit box, with the same
  eyes in white at the shape's eye centres. No horns, tuft or snout on any member, and nothing behind any face (no
  circle or plate).
- Only the head path and the colour differ between bots. States, eye drawings, timings and the activity mapping are
  the same code for every bot.

## States

| State | When (face.ts `goatBotFace`) | Eyes | Motion |
|---|---|---|---|
| waiting | something waits on the person (an open ask, a worker that needs you) | one open, one bent shut | still; GOAT 2 adds the blue needs-you dot (docs/structure/71) |
| failed | the last run failed and nothing newer came in | crossed strokes | still |
| reading | the person's message is the newest | lowered | sweep across a line and back, 2.6s cycle |
| working | the bot's thread or one of its workers runs | narrowed | blink, then a glance aside, 3.2s cycle |
| finished | a run just completed | happy arcs | still, for 4s (`FINISHED_MS`), then idle |
| idle | otherwise | open | still |
| sleeping | nothing for 2 hours (`SLEEP_AFTER_MS`) | shut, with a 'z' | still |

## Rules (v1 faceMotion.ts / useGoatBotFace.ts)

1. Only the eyes layer moves; the head never sways, tilts or hops.
2. At most one face on the page moves: the open chat's header face first, then a list face, then the rail
   (`FACE_MOTION_RANK`). Every other face shows its state still.
3. A face moves only while it is on screen, the window is visible and reduced motion is off. Under reduced motion
   the still eyes still say the state.
4. A state change fades in over 150ms (never on first paint).
5. No spinner where a face is shown: a working face is the signal. Spinners stay only where no face is drawn.
