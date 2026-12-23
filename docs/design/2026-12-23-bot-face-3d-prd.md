# One 3D bot face on every client: PRD

- Status: approved to build by the owner on 2026-12-23. Owner request: bring the 3D face prototype to web, desktop and the native apps, for GOAT and every member bot, with shared logic where possible.
- Base: `origin/goat2` at 2bbf04d3eb.
- Coordinator: GOAT thread "GOAT 디자인 철학과 TryGOAT.ai 개선".
- Reference build: branch `ref/bot-face-3d`, folder `reference/` (`engine.js`, `member.js`, `face.json`, `prototype.html`, captures). It shows the intended motion. It is not production code.

## 1. Problem

Verified in code at the base commit.

1. The same motion values are written three times: `packages/goat2-client/src/shared/botFaceMotion.ts`, `apps/mobile-ios/.../Bots/Tab/BotFaceMotion.swift`, and the retired React Native app. Android draws a still picture (`BotAvatarArt.kt`).
2. On web the head and the eyes run on different easing. While reading, the eyes reach the right edge at 0.77 s but the head is still tilted left at 0.70 s (measured in Chrome).
3. Looking right makes the right eye narrower (0.72 of its width) and the left eye wider (1.11). The eye on the side the bot looks toward gets smaller.
4. The head is a flat picture that shifts by at most 3.2 degrees. It cannot turn, nod or roll.
5. Member bots slide their eyes sideways and share none of GOAT's motion.

## 2. Goal

One engine turns a bot's state and the person's touch into a 3D face. GOAT and all 16 member shapes use it on web, desktop, iOS and Android, and they move the same way everywhere.

Not in this work: `apps/mobile` (being removed), the app icon and brand mark (stay 2D), the voice orb, new shapes or colours, sounds, haptics, a new setting, trygoat.ai.

## 3. What people see

### 3.1 Eyes
- A small glance keeps the normal eye shape.
- When the bot inspects something, long eyes first become round (0.28 s). As the head turns, only the eye on the side it looks toward grows, up to 1.4 times. The other eye keeps its size.
- Eyes move first. The head follows about 0.2 s later. A blink closes in 60 ms, opens slightly past full size (1.07), then settles. About one blink in seven is a double blink.
- Winking, sad, happy and sleeping eyes never change size.

### 3.2 Head
- At rest the face matches today's art for every state. Pixel difference against the current art is at most 0.5 percent of the filled area.
- The eyes lie on a ball. Turned away, they pass the edge and disappear. They never draw outside the head outline.
- GOAT's horns and ears are solid parts. They pass in front of and behind the head. Ears lag and flap when the head moves, jumps or lands.
- Member shapes are treated as a puffed-up outline with a depth of 0.8 of their width. Turning narrows them, and the back shows the mirrored outline. Shapes without ears get no ear motion.

### 3.3 Moves

| Move | Length | Notes |
|---|---|---|
| Inspect | 2.7 s | Round eyes, look one way, then the other |
| Glance, look up, tilt | 0.7 to 1.7 s | Small eye and head moves |
| Spin | 1.2 s | Winds up the other way, peaks near 900 degrees per second, settles |
| Forward flip | 1.3 s | Crouches, jumps, turns once forward, lands with a squash |
| Headbutt | 1.25 s | GOAT only. Pulls back, then pushes the horns forward |
| Hop, nod, shake | 0.8 to 1.0 s | Body squash starts before the lift |
| Ear flick | 0.7 s | GOAT only |

Member bots replace headbutt with nod and ear flick with a quick shiver.

### 3.4 States

| State | Motion |
|---|---|
| idle | Glances, looks up, inspects, flicks an ear. Rests between moves |
| reading | Reads a line in four steps and drops to the next line |
| working | Looks around, inspects, tilts. Now and then a flip or spin |
| waiting | Hops once to call, then tilts and nods while it waits |
| finished | Hops, spins once, then goes to idle after the current 4 s window |
| failed | Ears droop, head goes down with one slow shake, then still |
| sleeping | Head low, slow breathing, three small z marks |
| connecting | Half-closed eyes, still |

- Each state draws moves from a shuffled bag, so the same move never repeats back to back. The bot id seeds the order, so two bots do not move together.
- Full turns (spin, flip) happen at most once every 15 s by themselves.
- After 60 s in one state, pauses between moves become three times longer.

### 3.5 Touch

| Input | Where | Response |
|---|---|---|
| Pointer nearby | Web, desktop, hero size | Looks toward it for 1.4 s |
| Pointer over the face | Web, desktop, hero size | Eyes become round |
| Click or tap | Hero size, only where a click does nothing today | Nod, hop, spin, headbutt in turn. Four quick clicks make it dizzy |
| Drag | Hero size | The head turns with the pointer, keeps its speed on release, then faces front |
| Typing | Composer focused and a hero face on screen | Looks down toward the text |
| Send | Same | Nods |

A face inside a button keeps the button's click. Vertical page scroll always wins over a drag on touch screens. The face stays decorative for assistive technology and keeps its current state label.

### 3.6 Size

| Rendered size | Behaviour | Frame rate |
|---|---|---|
| Up to 20 px | Still, flat fill, as today | 0 |
| 21 to 27 px | Eyes, blinks, small head turns. Spin and flip become a nod | 30 |
| 28 to 55 px | All state motion, no touch | 30 |
| 56 px and up (hero) | Everything | 60 |

## 4. Design

### 4.1 One set of data, two engines

- `packages/bot-face/rig/face-rig.json` holds everything a designer would change: outlines and eye shapes already sampled to points, horn and ear parts, moves, state bags, spring values, size rules. It is generated by a script in `packages/bot-face` from the existing art, so no engine parses SVG.
- TypeScript engine in `packages/bot-face/src/engine/` for web, desktop and hosted web.
- Rust engine in a new crate `crates/goat2-bot-face` for iOS and Android, exposed by `crates/goat2-client-ffi` in a new module. The crate reads the same JSON at compile time and has no other dependency than serde.
- Both are plain calculation. No timers, no drawing, no platform calls.
- Golden file: `crates/goat2-bot-face/tests/fixtures/face-frames.json`. The TypeScript engine writes it, both test suites replay it. Register the pair in `scripts/client-parity-pairs.json` once that file is on goat2.

Why two engines: goat2 has no WebAssembly build of its own today. Adding one brings a new toolchain and a content-security change for a small calculation. The shared data and the golden file keep both sides equal. If the engine grows, compiling the Rust crate for the web stays possible because the calls are the same.

### 4.2 Calls (both languages)

```ts
type FaceState = "idle" | "reading" | "working" | "connecting" | "waiting" | "failed" | "finished" | "sleeping";
type FaceMove = "inspect" | "spin" | "flip" | "headbutt" | "hop" | "nod" | "shake" | "flick";

createFaceEngine({ rig: "goat" | BotShape, seed: string, sizePx: number, state: FaceState }): FaceEngine

interface FaceEngine {
  setState(state: FaceState): void;
  setSize(sizePx: number): void;
  play(move: FaceMove): void;
  lookAt(x: number, y: number, holdMs: number): void; // -1..1 from the face centre, y up
  setHover(on: boolean): void;
  tap(): void;
  dragStart(): void;
  dragBy(dxPx: number, dyPx: number, dtMs: number): void;
  dragEnd(): void;
  advance(dtMs: number): void;          // fixed inner steps of 1/120 s, dt capped at 50 ms
  frame(): FaceFrame;
  nextWakeMs(): number;                 // 0 while moving; otherwise how long the face may sleep
  rest(): FaceFrame;                    // the still picture of the current state
}

interface FaceFrame {                   // units of the 2 2 20 20 box
  transform: [number, number, number, number, number, number];
  layers: { role: "back" | "body" | "front" | "near" | "eyes"; opacity: number; points: Float32Array; ends: Uint16Array }[];
  sleepMarks: { x: number; y: number; opacity: number }[];
}
```

Layers are drawn in order: back, body, front, near, eyes above body but below front. Every contour runs the same direction, so a nonzero fill joins them without gaps. The random generator is the integer one in the reference build, so both languages give the same sequence.

### 4.3 Clients

- Web and desktop: one component draws the frame into an SVG by updating path data. It replaces the animated layers in `GoatBotFace.tsx` and the member face in `apps/web/src/face`.
- iOS: a `CADisplayLink` view updates `CAShapeLayer` paths. It replaces `BotFaceMotion.swift` and the layer view in `BotDrawnFace.swift`.
- Android: a Compose `Canvas` driven by `withFrameNanos`. It replaces the still `BotAvatar` drawing where a bot has a drawn face.
- Photo and generated avatars keep their current path and never use the engine.

### 4.4 Rules that stay

One moving face per screen, chosen by the current arbiter. A face moves only while it is on screen, the app is active and reduced motion is off. Reduced motion shows `rest()`. State changes swap the eyes inside a blink. No spinner next to a face. No circle behind a face. No CSS filter.

What changes in `docs/MOTION.md`: section 2.1 and 2.2 values, the 3.2 degree head limit, and the transform-only rule, which now allows path updates for the one moving face. The web lane rewrites those sections.

### 4.5 Budgets

| Check | Limit |
|---|---|
| Engine step plus frame, desktop Chrome | p95 at most 0.2 ms |
| Engine step plus frame through FFI, release build on a phone | p95 at most 0.5 ms |
| Idle face between moves | no frames scheduled |
| Off screen, background, reduced motion | no frames scheduled |
| Web bundle growth | at most 25 KB gzip including the rig |
| Rust library growth per Android ABI | at most 150 KB |

The prototype measured 0.05 ms per step and frame in desktop Chrome. Phones are not measured yet.

## 5. Work split

| Lane | Branch | Files it owns | Host | Starts after |
|---|---|---|---|---|
| F1 TypeScript engine and data | `feat/bot-face-3d-ts` | `packages/bot-face/**`, the golden file | cc-02 | this PRD |
| F2 Rust engine and FFI | `feat/bot-face-3d-rust` | `crates/goat2-bot-face/**`, new module in `crates/goat2-client-ffi`, workspace manifest | cc-06 | this PRD; merges after F1 |
| F3 Web and desktop | `feat/bot-face-3d-web` | `apps/web/src/face/**`, `apps/web/src/components/goatBot/GoatBotFace.tsx`, `apps/web/src/bot-home/{Face,BotFacePicker,NewBot}.tsx`, `docs/MOTION.md` | cc-04 | F1 merged |
| F4 iOS | `feat/bot-face-3d-ios` | `apps/mobile-ios/Sources/Features/Bots/Tab/Bot{FaceMotion,DrawnFace}.swift` and new files beside them | mac-studio | F2 merged and iOS Build 26 on goat2 |
| F5 Android | `feat/bot-face-3d-android` | `features/bots/tab/Bot{Avatar,AvatarArt}.kt` and new files beside them | cc-05, captures on lidge | F2 merged and Android Beta .25 on goat2 |

Each lane opens one pull request, gets an independent review (two rounds at most), and reports the exact head commit. The coordinator merges with that commit pinned after Fast CI is green. Native libraries are rebuilt on mbp-hub (iOS) and lidge (Android) for the next build after Build 26 and Beta .25.

## 6. Acceptance

1. Rest art: every state of GOAT and all 16 shapes is within 0.5 percent of today's art.
2. Golden: Rust and TypeScript replay every scripted case within 0.01 units and 0.1 degrees.
3. Eyes: at a full look in the inspect move, the leading eye is taller than the other by at least 1.3 times, and the other eye's scale is exactly 1.
4. Outline: over a full spin and flip of every shape, no eye point lies outside the head outline by more than 0.05 units.
5. Two simulated minutes in every state for every shape give finite numbers, and full turns stay at least 15 s apart.
6. `nextWakeMs()` is above 0 for at least 40 percent of two idle minutes.
7. Each client proves: one moving face per screen, stop when off screen, stop with reduced motion, no frames while asleep, light and dark captures at 24, 40 and 140 units, and a short recording of idle, working, finished and a drag.
8. The budgets in 4.5 are measured on a real client build. Anything not run is listed as NOT RUN.

## 7. Risks

| Risk | Handling |
|---|---|
| Motion distracts during long work | Longer pauses after 60 s, full turns at most every 15 s, one moving face per screen |
| Path updates cost more than transforms | Sleep between moves, 30 frames per second below hero size, measured budgets |
| The two engines drift | Shared data, golden file, parity check in CI |
| Native release timing | Starts after Build 26 and Beta .25. Does not hold them |
| Similar products | Behaviour was studied by watching and measuring. No code, path data or artwork from other products is used. The headbutt and ear motion are GOAT's own |

Undo: each client PR can be reverted alone. The old motion file stays until all clients have switched.
