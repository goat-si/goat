# Bot face 3D engine (lane F1)

## Goal
One engine in TypeScript turns a bot's state and the person's touch into a 3D face for GOAT and the 16 member shapes. It
comes with one data file and golden files that the Rust engine replays. The contract is
[the PRD](../2026-12-23-bot-face-3d-prd.md).

## Baseline & Audit Evidence
Baseline `5fc2ab037a`, 2026-12-23. Observed by reading and running the reference build on branch `ref/bot-face-3d`.

- Eyes of member shapes left the outline during a flip.
- Two full turns could follow each other, and the shuffled bag could draw one entry twice in a row.
- Idle breathed all the time, so a face never rested.
- Changing the state in the middle of a move made the head jump.
- Every step drew a random number, so the sequence depended on the frame rate.

## Decisions
| Decision | Why |
|---|---|
| The clock counts whole steps of 1/120 s, and a rest ends at a known step | A client that sleeps and one that draws every frame get the same pose |
| Random numbers are drawn only when something is planned | The sequence does not depend on frames or rests |
| The outline of horns and ears is sampled in 32 fixed directions | The reference build used a convex hull, whose point count can change with the last bit of a sine |
| Eyes are pulled straight in to the outline to clip them | Every shape has one distance per direction from its centre, so this gives the exact clip without a polygon library |
| A move that is cut short hands its pose to the springs, and the speed of its turn too | No jump when the state changes during a spin |
| A move the person asked for goes on when the state changes. The state's own moves wait for it | Sending a message nods, and the bot starts to read in the same moment |
| Size rules, state names and types are in `src/engine/still.ts`, without the rig | A page of still faces does not load the engine |
| Numbers inside the drawing travel in fields and typed arrays | A number passed to a call that is not inlined is allocated. The first version allocated 2 to 3 KB per frame |
| `nextWakeMs()` is at most one hour | A browser timer with an infinite delay fires at once |
| The art strings live in `packages/bot-face/scripts/goat-art.ts` | The package is a leaf and may not import `@goat2/client`. A test compares both |
| Working stops its bob after 60 s and then pauses eight times longer (coordinator, 2026-12-23) | Agents work for hours. The usual factor of three rests too little |

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/bot-face-3d-ts` | lane F1 | `packages/bot-face` | see the pull request |

## Verification Proofs
Commands and numbers are in the pull request, measured on its final commit.

NOT RUN: any client build. The web, iOS and Android lanes own those.

The independent review of `4acc84981b` passed with no P0 or P1. Its P2 findings are fixed in `6a06de0c0b`. A second round on that commit passed too, and its two P2 findings are fixed after it.

## Open Gaps
- `reading` never rests. A line of reading follows the last one after 0.12 s, or 0.36 s after a minute.
- Every client still has to draw the frames.
