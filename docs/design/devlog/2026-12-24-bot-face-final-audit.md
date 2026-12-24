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
