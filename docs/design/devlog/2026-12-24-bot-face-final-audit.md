# Bot faces after the final desktop audit

Follow-up to the desktop and web parity work (devlog 2026-12-24-desktop-native-parity). Three points of the final audit.

| Point | Cause | Change |
|---|---|---|
| New bot moved three faces at once | The two large previews had an exception to the one-face rule, and nothing told the faces behind a dialog to rest | The exception is gone. The preview in the face picker has the guide's place in the one slot. The stage reads which dialog is on top and rests every face outside it (`apps/web/src/face/openDialog.ts`) |
| GOAT's ears had a lumpy edge in a spin | Each horn and ear was drawn as two outlines on top of each other, a flat one and one around its balls. An ear that bends folds the flat one, and at an angle the two edges cross | One line around both, the furthest edge in each direction. The balls now touch the sides of the flat outline, so a part seen from its edge has a round end |
| A failed star lost its frown | Not a cut: its eyes and mouth lie on a small ball, so a look down squeezed the mouth flat. The clover had a real cut, by the notches beside its stem | The mouth of these two shapes moves up as the bot looks down (`mouthLift` in the rig) |

Both engines replay the same new `face-frames.json`. The rest pictures stay within 0.5 percent of the approved art, and no move, timing or seed changed.

## Proof

- `packages/bot-face/test/engine.test.ts`: "each keep one outline without a dent in every move and state" and "keeps a frown that can be read". On the old engine the first fails, the second fails for the star and the clover.
- `apps/web/src/face/oneMovingFace.browser.test.tsx` counts the moving faces on every frame. On the old stage New bot has the row, the face beside the name and the preview all moving.
- An independent review found no P0 or P1. Its five smaller findings are fixed: the browser's own `dialog` and the code join overlay count as dialogs, a card in a panel that calls itself modal does not, a touch made while the engine loads ends when a dialog opens, a tie between two outline points goes to the first one in both engines, and a sheet that stays on the page after closing has a test.

## Still open

- The clover's mouth is still cut at one corner while it reads or works and looks to the side. Its face sits low, right above the notches. Moving its eyes up, as was done for the star, would cure it, but that changes its still picture on web, iOS and Android, so it is a decision for the owner.

## Second round: corners in GOAT's ears

The single outline of the first round (`7d8c9ba1cd`) had corners. Three causes, all in the data and the line built from it:

- The drawn ear and horn had 40 points at equal steps, so a tight curve turned by 20 to 30 degrees at one point. The old
  engine had the same points, and its second outline of balls hid part of it.
- The line took the furthest point in 64 directions. Where the furthest point changed from the drawn outline to a ball,
  a straight piece met an arc.
- The balls of the first round were too large for a bent ear and stuck out of it.

Now the points follow the curve (one after every 8 degrees or 0.4 units), the balls were fitted against the old outline at
rest and against corners in every move, and each point of the line is averaged with two neighbours on both sides. An
average of a line without dents has no dents, and a horn tip stays sharp because its neighbours are the same point.

Turn within 0.1 units, away from horn tips and joints: at least 28 degrees in every state and move before, now at most 13
at rest and 18 in a move. The silhouette at rest differs from the engine before both rounds (`66c4f93c04`) by 0.16 to 0.28
percent. The remaining part is the underside of the ear, which used to curve inwards where it meets the head. One line
without dents runs straight there. The horn no longer flares where it meets the ear. That came from a ball, and the 2D art
has no flare.

`distanceInside` in the tests no longer allocates or takes a root for every edge, and the rim test asks for each point
once. The same cases take 0.4 to 0.8 s instead of 2.5 to 4.3 s.

The card for a locked device is no longer called modal, because it covers nothing. The code join overlay is a named modal
dialog that takes the focus, keeps it through its steps and gives it back.

The tests for dents and corners are in `packages/bot-face/test/ears.test.ts`. The worker chunk is 24,395 bytes gzip,
24,676 before this round, and its limit is unchanged.
