# Bot faces: whole edges, headbutts and black bots in dark (lane E)

## Goal
A turning head keeps its outline, black bots can be seen on a dark page, and faces do more than hop and spin.

## Baseline & Audit Evidence
Baseline `58e4140395`, 2026-12-24.

- Observed: in all 16 shapes and GOAT the eyes and the mouth reached the outline during a spin and a flip (distance 0).
- Observed: a black star drew a dotted line beside its mouth 0.44 s into a spin. Hidden parts of an outline ran along the
  edge there and back over slightly different points.
- Read: the headbutt was in no state bag, only the fourth of the taps, and the inspector drew its face at 54 px, below
  the 56 px from which a face takes touch.
- Observed: the worker chunk was 25,317 bytes gzip (zlib, default level), over its limit of 25,000.

## Decisions
| Decision | Why |
|---|---|
| The rim is in the shared engine, 0.36 units wide | Every client gets it, and the smallest gap of a rest picture is 0.38, so no still picture changes |
| A hidden stretch runs along the rim once, and a cut mark below 0.15 square units is dropped | Both leave no slivers for a dotted line |
| Mirrored outlines are stored as their right half | Saves about 1,200 bytes without changing a number |
| Working draws 1 headbutt in 15, idle 1 in 13, waiting 1 in 9 | A headbutt comes about as often as a spin or a flip |
| Waiting opens with a nod when the last move was a big one | Its hop had followed a big move for 171 to 195 of 1,000 bots that went from working to waiting |
| The generator takes a seed modulo 2^31 - 1, and 1 for 0 | The bot id `9ooytm` drew 0 for ever and never flipped |
| The narrow rim in dragged poses stays and is documented, 0.17 units on the cat | The eyes are held against the points of the outline, which lie far apart on a steep ear. Lines would cost more per frame, and nothing is cut |
| The edge light starts at 55 percent and ends at 24 percent white | Stronger light turned black into grey |
| The click on the inspector face still opens the face editor | A face inside a button leaves the click to it. Coordinator, 2026-12-24 |

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/desktop-native-parity-faces` | lane E | engine, web face, motion documents | `90564a8d96` before this entry, `ccb770bc9f` for the review fixes |

## Verification Proofs
- The rim test fails on the baseline engine for all 17 heads and passes now. The lowest distance is 0.27 units.
- Both engines replay the golden files within 0.0005 units.
- 50 seeds of 10 minutes for GOAT, cat, star and hex: working 0.96 headbutts a minute beside 0.72 spins and 0.71 flips.
  Full turns stay 15.0 s apart, and no big move follows another.
- 408 of 408 rest pictures and 16 of 16 outlines are the same as on the baseline.
- Engine time per frame: 5 to 9 microseconds before, 6 to 23 after.

Review fixes at `ccb770bc9f`:
- Each new test fails without its fix: the nod in both engines, the seed, `RIM_POINTS` at 1, and the edge light taken from
  the still picture, the painter or the page's colours.
- With the edge light the still and the canvas picture of a black bot differ in 1.0 to 1.4 percent of the pixels, without
  it on one side in 44 to 59 percent.
- 1,000 bots from working to waiting: 171 nods, 829 hops, no two big moves in a row. Full turns stay 15.0 s apart.
- The worker chunk is 24,777 bytes gzip, 24,744 before the fixes.
- Android, with a library of this commit: 150 face, pairing and first connection tests pass.
- iOS on the Mac, with a library of this commit: 58 tests pass (`BotFaceTests`, `BotFaceFactsTests`,
  `Build29SharedCoreTests`). For this run only, the package linked the library on macOS and `finishShake()` stood outside its
  UIKit condition.
- `BotFaceOnScreenTests` told a full turn by the width of the outline, which a hop and a headbutt change as much. It reads
  the eyes now, as Android does, with the same limits.

Second review, at `0943399c28`:
- A move from an opening, a celebration or a person counts as the last one now, so the next draw does not repeat it. In
  `thr-33` a nod had followed the opening nod of waiting. It is a golden case, and removing the fix fails both engines.
- The edge light test also covers GOAT in a dark colour and checks that the light is there. It fails without the light in
  `GoatBotFace.tsx` and without the dark value of `--g3d-edge`.
- The worker chunk is 24,782 bytes gzip, 24,777 before. The move counts stay within 0.01 a minute.

NOT RUN: `BotFaceOnScreenTests` (29 tests, they need an iOS Simulator), the growth of the phone libraries, the packaged
desktop app, Safari and Firefox.

## Open Gaps
- The phones draw near-black bots without the edge light until `BotFacePaint.swift` and `BotFacePaint.kt` get it.
- GOAT in a colour of the person's uses the strong sheen of the white GOAT in dark (`--g3d-sheen`), which shows as a grey
  spot on dark colours. It was so before.
