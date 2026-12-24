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
| The edge light starts at 55 percent and ends at 24 percent white | Stronger light turned black into grey |
| The click on the inspector face still opens the face editor | A face inside a button leaves the click to it. Coordinator, 2026-12-24 |

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/desktop-native-parity-faces` | lane E | engine, web face, motion documents | `90564a8d96` before this entry |

## Verification Proofs
- The rim test fails on the baseline engine for all 17 heads and passes now. The lowest distance is 0.27 units.
- Both engines replay the golden files within 0.0005 units.
- 50 seeds of 10 minutes for GOAT, cat, star and hex: working 0.96 headbutts a minute beside 0.72 spins and 0.71 flips.
  Full turns stay 15.0 s apart, and no big move follows another.
- 408 of 408 rest pictures and 16 of 16 outlines are the same as on the baseline.
- Engine time per frame: 5 to 9 microseconds before, 6 to 23 after.

NOT RUN: iOS and Android builds and tests, the packaged desktop app, Safari and Firefox.

## Open Gaps
- The phones draw near-black bots without the edge light until `BotFacePaint.swift` and `BotFacePaint.kt` get it.
- GOAT in a colour of the person's uses the strong sheen of the white GOAT in dark (`--g3d-sheen`), which shows as a grey
  spot on dark colours. It was so before.
