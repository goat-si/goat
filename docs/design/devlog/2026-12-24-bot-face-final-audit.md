# Bot faces after the final desktop audit

Follow-up to the desktop and web parity work (devlog 2026-12-24-desktop-native-parity). Three points of the final audit.

| Point | Cause | Change |
|---|---|---|
| New bot moved three faces at once | The two large previews had an exception to the one-face rule, and nothing told the faces behind a dialog to rest | The exception is gone. The preview in the face picker has the guide's place in the one slot. The stage reads which dialog is on top and rests every face outside it (`apps/web/src/face/openDialog.ts`) |
| GOAT's ears had a lumpy edge in a spin | Each horn and ear was drawn as two outlines on top of each other, a flat one and one around its balls. An ear that bends folds the flat one, and at an angle the two edges cross | First one line around both. Now a row of balls that fills the drawn outline and bends like a spine (third round, below) |
| A failed star lost its frown | Not a cut: its eyes and mouth lie on a small ball, so a look down squeezed the mouth flat. The clover had a real cut, by the notches beside its stem | The mouth of these two shapes moves up as the bot looks down (`mouthLift` in the rig) |

Both engines replay the same new `face-frames.json`. The rest pictures stay within 0.5 percent of the approved art, and no move, timing or seed changed.

## Proof

- `packages/bot-face/test/engine.test.ts`: "keeps a frown that can be read". On the old engine it fails for the star and the clover. The ears have their own file, `ears.test.ts`.
- `apps/web/src/face/oneMovingFace.browser.test.tsx` counts the moving faces on every frame. On the old stage New bot has the row, the face beside the name and the preview all moving.
- An independent review found no P0 or P1. Its five smaller findings are fixed: the browser's own `dialog` and the code join overlay count as dialogs, a card in a panel that calls itself modal does not, a touch made while the engine loads ends when a dialog opens, a tie between two outline points goes to the first one in both engines, and a sheet that stays on the page after closing has a test.

## The clover's mouth (2026-12-25)

The rim cut a corner off the clover's mouth in most frames of reading and a third of those of working, by up to 0.7 units, and in
some of a failure. Its face sits low, right above the notches beside the stem. The cat, the flower, the pebble and the ghost had the
same fault for a few frames, by up to 0.35, 0.11, 0.12 and 0.09 units. The star and the other shapes had none.

The first version (`fd9c3b6fd6`) measured the mouth in every frame and moved the face up by as much as was missing. The mouth was
whole, but the clover needs the rise only at the sides. At every look from one side to the other the face sank and sprang up
again within about 80 ms, 17 to 18 times in 30 s of reading. So the rise no longer depends on the look:

- **A fixed rise per state.** The rig holds it for the clover: 0.7 units in reading, 0.4 in working, 0.75 in failed. These are the
  heights its own looks need. The other states need none, and a higher face would take the eyes into the upper notches there.
- **Changing the state.** The rise has a spring, like the look up and down. The eyes of the last state keep their height until the
  lids have closed over them.
- **The cat, the flower, the pebble and the ghost** were cut only when they looked down. Their mouth moves up with the look
  (`mouthLift`), as on the star and the clover. The eyes stay where they were.
- **The still picture has the rise too.** In `b8bc7e7d54` a new live face began at the old height and rose by 1.9 px at 56 px
  before it sank with its first look. Now the rest pose of a state has that state's rise and the spring starts there. The web's
  still SVG reads the same numbers (`SHAPE_RISE` in `still.ts`), and iOS and Android draw the Rust rest picture. Only the
  clover's still pictures in reading, working and failed changed. All others are identical, in the engine and in the SVG.
- The engine measures nothing while it runs.

With the same seeds, the eyes of the 15 other shapes now move in every frame exactly as in the engine before `fd9c3b6fd6`. The
clover's move the same way, higher by the fixed rise.

Tests: `packages/bot-face/test/mouth.test.ts`. The mouth is whole from the first frame over 30 s of five states with three
seeds, which fails before `fd9c3b6fd6`. The face does not jump over 30 s of reading and working with four seeds, which fails on `fd9c3b6fd6`. The rise
eases from state to state. The first live frame is the still picture for every shape and state, and the height holds while a face
starts or changes between a still size and a moving one, which fails on `b8bc7e7d54`.
The golden file has the clover at its start and while it sinks after a failure.

A frame of the clover takes 12 to 14 microseconds in the TypeScript engine, against 23 to 26 in `fd9c3b6fd6` and 16 to 17 before it.
The worker chunk is 24,614 bytes gzip. NOT RUN: the packaged app and a real phone.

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

## Third round: the ears as they were, without the fault in the moves

The second round (`aab5cd9915`) was refused. Its ears were less round at rest than the original, and in a flip they had
straight pieces. One line without dents cannot follow a drawn ear, whose lower side is hollow. So the ears and horns are
built in another way.

- **At rest.** Each part is a row of balls, each as large as fits into the drawn outline at that place. A piece goes around
  every two neighbours and one fill joins them, so the row has the outline's own shape, hollow side included.
- **Bending.** The old engine turned every point about one pivot by its own angle, which stretches the outer side and
  leaves a dent. Now the row bends like a spine, each step from the ball before it.
- **The inner side of the bend.** One more piece from the root fills the hollow where the ear leaves the head. Past 16
  degrees, which no state reaches at rest, it goes further out, or the fold would have a crease.
- **Thickness.** A ball is 0.8 as deep as it is wide, so a part seen from its edge gets narrow but never thin as a sheet.

What `packages/bot-face/test/ears.test.ts` checks:

| Check | Limit | Now | `66c4f93c04` |
|---|---|---|---|
| Distance to the visible edge of `66c4f93c04` at rest, all 8 states | 0.07 units, 0.2 at the joint of horn and ear | passes | the reference |
| Outward corner within 0.1 units, away from horn tips and joints | 20 degrees | 13 | over 28 |
| Inward corner, measured the same way | 20 degrees | 18 | over 30 |
| Hollow on the outer side of an ear | 0.03 units | 0.024 | 0.32 in a flip |
| How far straight pieces cut into the curve | 0.013 units, about half a pixel at 1000 px | 0.0094 | not measured |

`7d8c9ba1cd` and `aab5cd9915` fail the comparison at rest.

The first version of this (`9625b54492`) drew every piece whole, up to 9,400 points in a frame. Now a piece leaves out its
round back, which the piece before it covers, and its round front, which the piece after it covers. A piece that lies inside
a neighbour is three points. That is at most 2,300 points, with a finer row for the horns, whose edge was a little angular.
Filled pictures of 720 frames differ from the first version by 605 of 23.7 million samples, all within 0.002 units of an edge.

| | `66c4f93c04` | `aab5cd9915` | `9625b54492` | now |
|---|---|---|---|---|
| Most points in a frame | 760 | 952 | 9,400 | 2,297 |
| TypeScript engine, microseconds a frame | 5 | 20 | 23 | 29 |
| Rust engine, frame_time on a Mac, middle and p95, microseconds | 4.5, 5.6 | | 23, 27 | 19, 26 |
| Drawing in headless Chromium, 192 px, ms a frame | 0.18 | 0.17 | 0.74 | 0.26 |
| Worker chunk, bytes gzip | | 24,395 | 24,378 | 24,633 |

The golden file holds every second point of the horns and ears and the count of all of them. NOT RUN: the time on a real phone.

At 1000 px a close look still finds faint straight pieces around the ends of the ears, less than half a pixel deep. The original
has coarser ones there.
