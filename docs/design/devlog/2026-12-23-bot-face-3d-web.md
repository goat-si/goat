# Bot face 3D on web and desktop (lane F3)

## Goal
Web and desktop show the 3D face of lane F1. One face per screen moves, answers touch and typing, and guides the first
run. All others are plain still pictures. The contract is [the PRD](../2026-12-23-bot-face-3d-prd.md).

## Baseline & Audit Evidence
Baseline `403a5b084f` (last commit of lane F1, on goat2 as `a8e877c4a2`), 2026-12-23. The PRD was read at `79e44965b7` on goat2, which has newer
budgets than the baseline.

- Observed: a canvas on the page's own thread took 26.6 ms per second for a working hero face and 15.1 ms for a list face
  on an Apple M4 (limits 8 and 5). An empty `requestAnimationFrame` loop alone takes 5.8 ms there.
- Observed: the old sleeping still differed from the engine's rest picture, so a face jumped when it began to move.
- Observed: the welcome guide was a grey round member face, and it lost the motion slot to bots behind the dialog.

## Decisions
| Decision | Why |
|---|---|
| The engine and its canvas run in a worker (`apps/web/src/face/face.worker.ts`) | The page's thread cannot meet the budget with any drawing at 60 frames per second |
| Without worker or offscreen canvas the face stays still | A second renderer on the page would miss the budget |
| The sleeping still is generated from the engine (`apps/web/scripts/build-sleep-art.ts`), and a test fails when it is stale | Coordinator, 2026-12-23. Both pictures stay the same without tuning by hand |
| A lid that bends more than a matrix can follow is written as an outline. Today that is the star | One limit of 0.5 percent for every shape |
| The slot is settled once per turn, after every claim is in | A list of a hundred faces creates one engine |
| A new failure ranks like a waiting bot until its head shake is over, then below everything | It gets its one shake and does not keep the slot |
| The welcome guide is GOAT and ranks above every face behind its dialog | Lane F3. The PRD names GOAT as the guide |
| The Ready step asks for its spin after the hop | The engine skips its own spin when a full turn happened in the last 15 s |
| The old 2D choreography, the z mark, the paired eye art and their helpers are removed from `packages/goat2-client` | The web face was their last user after goat2 retired the React Native app (#7118) |
| The worker redraws when the browser gives a lost canvas back, and the still face shows in between | A resting face asks for no frame, so it stayed invisible after a restart of Chrome's GPU process. Swapping in the still face at every rest would jump: a failed, working or waiting face rests in another pose |
| A face that stops with the page's rest (#7150) goes back to its still picture and starts again from it (coordinator, 2026-12-24) | The rest can last for hours in a background window. A paused canvas would show a closed eye or the back of the head all that time |
| News in the welcome flow (a machine joins, an agent connects) counts as a change on screen, so it wakes a page that rests | Adding a machine takes longer than 20 s, so the guide mostly stood still for it |
| The star's face went up by 1.5 units in `packages/bot-face/src/shapes.ts`, eyes and mouth together | Its mouth lay on the lower edge of the body. The mouth hangs at a fixed distance below the eyes in both engines, so a place of its own would need a new rig field and code in both |
| Every start of a face takes the next of 17 seeds that bring a working bot no full turn in the first 8 s | With the bot id as seed 189 of 600 bots turned in the first 2 s, and again at every start |

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `fix/bot-face-web-followup` | lane F3 | welcome guide on a resting page and its clock, the star's face | see the pull request |
| `feat/bot-face-3d-web` | lane F3 | web and desktop face, first run, motion documents | see the pull request |

## Verification Proofs
The commits named here are from before the rebase. They are one commit on goat2 now, and its checks are in the pull request.

- Main thread above an empty page, build of `bbc25f467e`, Apple M4, Chrome 159, hardware canvas: hero 140 px 0.83 ms per
  second working and 0.88 reading (limit 8), list 40 px 0.50 working (limit 5). All of Chrome together used 164 ms of CPU
  per second for the working hero face and 90 ms for the working list face.
- Independent review of `6da1f6ac3f`: one P1, two P2, four P3. A bot that failed while it was moving kept the slot. A
  face behind a dialog took the slot from the guide. A missing worker file was asked for once per face. A lost release
  left the head held. The greeting could sleep too long. Requests piled up after a failed load. These six are fixed, each
  with a test that failed before except the last. The seventh is the first open gap below.
- Second and last review round, on `958e065956`: the P1 is closed and no P0 or P1 was left in the product code. It failed
  the commit for one unreliable test and found one P2 and one P3. A touch drag on a still face ended after its first step.
  Faces did not come back by themselves after a failed load. All three are fixed with tests. No third round looked at them.
- The unreliable test asked the test server for a missing file, which takes 0.02 to 3.4 s without any code of this lane. It
  now uses a revoked address and passed 20 of 20 runs.
- After all fixes: 49 browser tests in `src/face` and a clean type check.
- Before them, on `3c053a33aa`: 568 unit tests of the face, first run and bot home, 70 in `packages/bot-face`, 423 in
  `packages/client-runtime/src/goatBot`.
- `welcome-popup`, `onboarding-o1-pitfalls` and `bot-face-avatar-ux` end to end on `bbc25f467e`: 13 pass and 4 fail. The
  same 4 fail at the same lines on the baseline.
- Start-up size and the worker chunk are in the pull request, measured on its final commit.
- Electron 45.7.0 with the desktop app's own scheme and content security policy (`ElectronProtocol.ts`) and the built
  faces page of `bbc25f467e`: one face moves, reduced motion stops it, no console errors.

NOT RUN: the packaged desktop app with its host. Safari and Firefox.

## Open Gaps
- An engine cannot be told how long ago the face turned or how old its state is. A turn can still follow another one in less than 15 s when the face stops right after it and starts again soon, and the calm after 60 s begins anew.
- The nod on send is not visible in the bot chat. Its only hero face belongs to the empty state, which leaves when the
  message appears.
- The worker chunk is 0.1 KB below its limit, so the next addition to the engine's data needs room.
- The worker and the GPU still do the drawing. The budgets only cover the page's thread.
