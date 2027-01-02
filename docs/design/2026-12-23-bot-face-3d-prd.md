# One 3D bot face on every client: PRD

> **Status 2027-01-02:** Built on web, desktop, iOS and Android. [MOTION.md](../MOTION.md) §2 describes what ships. Section 1 and the work split in section 5 show the state before the build.

- Status: approved to build by the owner on 2026-12-23. Owner request: bring the 3D face prototype to web, desktop and the native apps, for GOAT and every member bot, with shared logic where possible.
- Base: `origin/goat2` at 2bbf04d3eb.
- Review: one independent review on 2026-12-23 (1 P0, 6 P1, 10 P2), then PASS in the second round. All findings are folded into this version.
- Coordinator: GOAT thread "GOAT 디자인 철학과 TryGOAT.ai 개선".
- Reference build: branch `ref/bot-face-3d`, folder `reference/` (`engine.js`, `member.js`, `face.json`, `prototype.html`, captures). It shows the intended motion. It is not production code.

## 1. Problem

Verified in code at the base commit.

1. The same motion values are written twice: `packages/goat2-client/src/shared/botFaceMotion.ts` and `apps/mobile-ios/.../Bots/Tab/BotFaceMotion.swift`. Android draws a still picture (`BotAvatarArt.kt`). iOS knows four of the eight states and Android two.
2. On web the head and the eyes run on different easing. While reading, the eyes reach the right edge at 0.77 s but the head is still tilted left at 0.70 s (measured in Chrome).
3. Looking right makes the right eye narrower (0.72 of its width) and the left eye wider (1.11). The eye on the side the bot looks toward gets smaller.
4. The head is a flat picture that shifts by at most 3.2 degrees. It cannot turn, nod or roll.
5. Member bots on web use the same flat motion. On iOS their eyes only slide sideways.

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
- At rest the face matches today's web art for every state (`goatBotSplitEyeArt` at GOAT's and at each member shape's eye centres). iOS and Android move to that art. The one exception is sleeping, see 3.4. Pixel difference against the current art is at most 0.5 percent of the filled area.
- The eyes lie on a ball. Turned away, they pass the edge and disappear. The engine clips every eye contour 0.36 units inside the body outline, so a rim of the body colour stays around it. Steep sides and notches make it narrower, 0.17 units at the least (the cat, dragged to look far up or down).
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
| Wake up | 1.4 s | Eyelids open halfway, close again, then open wide and round. Ears shake, the head comes up, eyes settle. Plays by itself whenever a face leaves sleeping |

Member bots replace the headbutt with a bump of the whole body (1.15 s: draws back to 0.86 of its size, lunges to 1.2, flattens a little and springs back) and the ear flick with a quick shiver.

### 3.4 States

| State | Motion |
|---|---|
| idle | Glances, looks up, inspects, flicks an ear. One move in 13 each is a nod, a head shake, a hop and a headbutt. Completely still between moves, no breathing |
| reading | Reads a line in four steps and drops to the next line |
| working | Looks around, inspects, tilts, nods. Now and then a headbutt, hop, flip or spin |
| waiting | Hops once to call, or nods when the last move was a big one, then tilts and nods while it waits. One move in nine is a headbutt toward the person |
| finished | One of five celebrations: hop and spin, flip and nod, hop and headbutt, two hops, nod and hop. Never the same twice in a row, and none with a full turn within 15 s of the last one. Goes to idle after the current 4 s window |
| failed | Ears droop, head goes down with one slow shake, then still |
| sleeping | No z marks (owner decision, 2026-12-23). The face itself sleeps: eyelids closed in a downward curve, head tilted 6 degrees and lowered 9, body slightly settled, ears hanging. It breathes twice (about 10 s), then stays still. An ear flick or shiver about once a minute. At 56 px and up a small round mouth opens and closes with the breaths. Captures: `reference/sleep.png`, rows A and B |
| connecting | Half-closed eyes, still |

- Each state draws moves from a shuffled bag, so the same move never repeats back to back, also not the one a state opens with or a person asks for. Two big moves (spin, flip, headbutt, bump, hop) never follow each other without a small one between them. A celebration is the exception: its first move may follow a big one or repeat the last move, and it may hold two big ones. The bot id seeds the order on iOS and Android, so two bots do not move together. On web a face starts anew more often, so each start takes the next of a short list of seeds that bring a working bot no full turn in the first 8 s. The seed is FNV-1a (32 bit) over the UTF-16 units of the id, and 1 when the result is 0. The generator takes it modulo 2^31 - 1, again with 1 for 0, or such a bot would draw the same number for ever.
- Only a run that the thread card calls completed (`latestRunOutcome`) leads to finished. A run that a person stopped, that was interrupted, or whose end is unknown leaves the face at rest, also when part of the answer has arrived. A stopped worker still counts as the newest end, so an older success is not celebrated in its place. Failed follows the card's status.
- Full turns (spin, flip) happen at most once every 15 s by themselves, across state changes. A turn the person asks for by touch is not limited.
- After 60 s in one state, pauses between moves become three times longer. In working they become eight times longer, and its small bob stops too.

### 3.5 Touch

| Input | Where | Response |
|---|---|---|
| Pointer nearby | Web, desktop, hero size | Looks toward it for 1.4 s |
| Pointer over the face | Web, desktop, hero size | Eyes become round |
| Click or tap | Hero size, only where a click does nothing today | A random nod, hop, spin, flip, headbutt or head shake, never the last one again. Four quick clicks make it dizzy |
| Drag | Hero size | The head turns with the pointer, keeps its speed on release, then faces front |
| Typing | Composer focused and a hero face on screen | Looks down toward the text |
| Send | Same | Nods. A sleeping bot plays the wake move instead, without the nod |

Direct touch takes the screen's one motion slot until 3 s after the last input, then gives it back. A face inside a button keeps the button's click. Vertical page scroll always wins over a drag on touch screens. The face stays decorative for assistive technology and keeps its current state label.

### 3.6 First run

The welcome flow is where most people meet GOAT, so the face acts as the guide. The flow, its steps and its copy do not change.

Web and desktop (`WelcomeShell`, 100 px):

| Step | Face |
|---|---|
| Greeting | Starts asleep for 0.8 s as today, wakes up, hops once, then looks at the person |
| Name | Looks down at the field, follows the text while the person types, nods when the name is saved |
| Machines | Looks toward the list, hops when a machine joins |
| Agents and preferences | Looks at the content when the step opens, nods when an agent connects |
| Saving or an error | The connecting face while saving. On an error the head dips once, without the failed face |
| Ready | Hop, then spin, then faces the person |

The face reacts to touch here as in any hero size. A step change never waits for a move, and buttons work from the first frame. With reduced motion the greeting shows the awake rest picture.

iOS and Android: when no machine is paired yet, the first connection screen shows the GOAT face above the title. It wakes up once, looks toward the scanner or code field while in use, shows the connecting face while pairing, and hops and spins when pairing succeeds. Once a machine is paired, that screen keeps today's layout.

The size of that face follows the room on the screen, by the same rule in both apps:

- The sign-in buttons and the whole scan card stay visible without scrolling. "Paste pairing link" and the text below it may move below the first screen.
- The face is 96 units where the paste button stays in view as well, otherwise 72 units with closer spacing. It is left out when 72 units do not fit, or with accessibility text sizes.
- The page visibly goes on below the scan card, at least with the upper part of the paste button. There is no extra hint for it.
- A common screen size is never within a unit or two of the next step, whatever its system bars.
- The order and labels for screen readers stay. The size is decided once, so nothing jumps when the keyboard opens or pairing starts.
- When the screen turns, the size is decided again and the page starts at the top, unless the person is typing.
- With no machine paired when the page opened, its title stays "Pair a machine" until the person leaves it.
- Android asks about notifications after the happy face, 4 s after pairing. Without a face or animations, or when the person leaves the page, it asks at once.

| Screen on Android, in dp | Face |
|---|---|
| 360 x 640 | none |
| 360 x 780, 360 x 800 | 72 |
| 393 x 851, 411 x 891, 412 x 915 | 96 |

On iOS the note about the AI provider above the scan card counts as well, so the face there is 96, 72 or 56 points, whichever is the largest that leaves the sign-in buttons, the note and the whole scan card in view, and an iPhone 13 mini or SE shows none.

### 3.7 Size

| Rendered size | Behaviour | Frame rate |
|---|---|---|
| Up to 20 px | Still, flat fill, as today | 0 |
| 21 to 27 px | Eyes, blinks, small head turns. Spin and flip become a nod | 30 |
| 28 to 55 px | All state motion, no touch | 30 |
| 56 px and up (hero) | Everything | 60 |

Moves leave the 2 to 22 box (a flip reaches about y = -5). The engine exports the largest bounds per size rule, and jumps are half as high below hero size. Clients draw without clipping to the box.

## 4. Design

### 4.1 One set of data, two engines

- `packages/bot-face/rig/face-rig.json` holds everything a designer would change: outlines and eye shapes already sampled to points, horn and ear parts, moves, state bags, spring values, size rules. It is generated by a script in `packages/bot-face` from the existing art, so no engine parses SVG. Web art is the reference.
- TypeScript engine in `packages/bot-face/src/engine/` for web, desktop and hosted web.
- Rust engine in a new crate `crates/goat2-bot-face` for iOS and Android, exposed by `crates/goat2-client-ffi` in a new module. The crate turns the same JSON into constant tables at build time and has no run-time dependency. It also holds the shared state function: which face state to show, with the hold, the finished window and the two-hour sleep rule of `packages/goat2-client/runtime/goatBot/face.ts`, checked by its own golden cases.
- Both are plain calculation. No timers, no drawing, no platform calls.
- Golden files: `packages/bot-face/fixtures/*.json`, owned by the TypeScript lane. They stay out of `crates/`, because the workspace takes every folder there as a crate and would fail to load before the Rust lane merges. The TypeScript side writes them, both test suites replay them. Register the pair in `scripts/client-parity-pairs.json` once that file is on goat2.

Why two engines: goat2 has no WebAssembly build of its own today. Adding one brings a new toolchain and an asynchronous load for a small calculation. The shared data and the golden file keep both sides equal. If the engine grows, compiling the Rust crate for the web stays possible because the calls are the same.

### 4.2 Calls (both languages)

```ts
type FaceState = "idle" | "reading" | "working" | "connecting" | "waiting" | "failed" | "finished" | "sleeping";
type FaceMove = "inspect" | "spin" | "flip" | "headbutt" | "hop" | "nod" | "shake" | "flick" | "wake";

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
  advance(dtMs: number): void;          // see Time below
  frame(): FaceFrame;
  nextWakeMs(): number;                 // 0 while moving; otherwise how long the face may sleep. Only setState, setSize, play, lookAt, setHover, tap and the drag calls reset it to 0
  rest(): FaceFrame;                    // the still picture of the current state
}

interface FaceFrame {                   // units of the 2 2 20 20 box
  transform: [number, number, number, number, number, number];
  layers: { role: "back" | "body" | "eyes" | "front" | "near"; opacity: number; points: Float32Array; ends: Uint16Array }[];
  lift: number;                         // height above the ground, for the shadow
}
```

Time. The engine keeps its own clock with inner steps of 1/120 s. The part of dt that falls inside a rest counts in full, so a face that slept 1.5 s wakes on time and the 15 s and 60 s rules stay correct. The part that falls inside motion is capped at 50 ms, so a stalled frame does not make the head jump.

Layers come in paint order: back, body, eyes, front, near. Every contour runs the same direction, so a nonzero fill joins them without gaps. The random generator is the integer one in the reference build, so both languages give the same sequence.

Painting, the same on every client:

| Part | GOAT, default colour | GOAT with a custom colour | Member shape |
|---|---|---|---|
| back, body, front | Today's dome gradient, placed once in face units (centre 9.75, 8.55, radii 12.7 and 11.2) and shared by the three layers | The custom colour with today's highlight | The shape's colour as today |
| eyes | `--g3d-eye` | White | As today |
| near | #30333A in light, #C3C9D4 in dark, with the layer's opacity | White at 12 percent times the layer's opacity | Not used |
| Lower sheen | Once, clipped to back, body and front joined as one path | Same | As today |
| Ground shadow (hero) | Ellipse at (12, 21.2). Does not follow the transform, shrinks and fades with `lift` | Same | As today |
| Needs-you dot | Drawn by the client at today's place. Does not follow the transform | Same | Same |

A body darker than #303030 gets one more light in dark, painted last over back, body and front and under the eyes: white from 0 at 55 percent to 24 percent at the edge of its box, for GOAT from the middle and the radii of the head. Up to 20 px stays one flat colour, plus that light. Paint the sheen and the custom-colour highlight once over the joined outline, after front and near, and never over the eyes.

### 4.3 Clients

- Web and desktop: the one moving face draws on a canvas. Every still face stays plain SVG and never creates an engine. The canvas replaces the animated layers in `GoatBotFace.tsx` and the member face in `apps/web/src/face`.
- iOS: a `CADisplayLink` view updates `CAShapeLayer` paths. It replaces `BotFaceMotion.swift` and the layer view in `BotDrawnFace.swift`.
- Android: a Compose `Canvas` driven by `withFrameNanos`. It replaces the still `BotAvatar` drawing where a bot has a drawn face.
- Photo and generated avatars keep their current path and never use the engine.
- The native apps get the missing states from the shared Rust state function. Android gets an arbiter with the same rules as web and iOS.

Every place that draws a face:

| Place | Behaviour |
|---|---|
| Web bot home header, empty chat, sidebar, rail, rows | By size, through the arbiter |
| Web and desktop welcome flow, native first connection screen | Hero, see 3.6 |
| Web, iOS and Android new-bot and edit previews, iOS settings preview | The large preview moves while visible. On web it goes before every other face in the one slot, and faces behind a dialog rest (2026-12-24). Shape-choice tiles stay still |
| iOS `GoatBotEmptyChatView` hero, Android `GoatBotHomeSheet` | Hero |
| iOS and Android bot list rows, chat header | By size, through the arbiter |
| iOS `InboxFocusView`, `WorkspaceShellView`, `WorkspaceRetainedSlots` | Still, new rest art |
| Desktop and hosted web | Same component as web |

### 4.4 Rules that stay

One moving face per screen, chosen by the current arbiter. A face moves only while it is on screen, the app is active and reduced motion is off. Reduced motion shows `rest()`. State changes swap the eyes inside a blink, which replaces the 150 ms fade. No spinner next to a face. No circle behind a face. No CSS filter.

What changes in `docs/MOTION.md`: section 2.1 and 2.2 values, the 3.2 degree head limit, the transform-only rule, which now allows path updates for the one moving face, the single joined outline (now drawn as layers that join without gaps), the 150 ms fade, the sleeping z mark, and the rule that a failed face never moves. The preview exception stays. The web lane rewrites those sections and the same rules in `DESIGN.md` and `.agents/skills/goat2/references/design-system.md`.

### 4.5 Budgets

Agents work for hours, so the face has to be close to free.

Measured on 2026-12-23 with the first TypeScript engine in headless Chrome on an M-series Mac, main-thread time per second above an empty page:

| Moving face | SVG paths | Canvas |
|---|---|---|
| 140 px, 60 frames per second | 15.9 ms | 5.3 ms |

GPU time and phones are not measured yet.

| Check | Limit |
|---|---|
| Web, one moving hero face, main thread | 8 ms per second above an empty page |
| Web, one moving list face, main thread | 5 ms per second above an empty page |
| Engine step plus frame, desktop Chrome | p95 at most 0.05 ms |
| Engine step plus frame through FFI, release build on a phone | p95 at most 0.3 ms |
| Rest between moves, any state | No frames scheduled. A timer wakes the face |
| Rest share | Idle at least 40 percent. Working and waiting at least 40 percent after the first 60 s. Sleeping at least 95 percent after the first 15 s. Reading has no share of its own, because goat2 ends it after 90 s (`GOAT_BOT_READING_LIMIT_MS`) |
| Off screen, background, reduced motion | No frames, no timers |
| 100 bots in a list | One engine at most. Still faces add no work after the first paint |
| Web start-up bundle | No growth over 2 KB gzip. The engine and rig load in their own chunk, after first paint, when a face first has to move |
| That chunk | At most 25 KB gzip |
| Rust library growth per Android ABI | At most 150 KB |

Rules for every client:
- One frame clock for the one moving face. It stops completely while the engine rests.
- No component, view or composition update per frame. Only the drawing changes.
- Buffers, paths and paints are created once and reused. A frame that would look the same is not drawn.
- iOS turns implicit layer animations off, asks for at most 60 frames per second on 120 Hz screens, and pauses the display link while resting. Android reads the frame only in the draw phase, so nothing recomposes.
- Until the engine has loaded, and whenever it fails to load, the still face is shown.

## 5. Work split

| Lane | Branch | Files it owns | Host | Starts after |
|---|---|---|---|---|
| F1 TypeScript engine and data | `feat/bot-face-3d-ts` | `packages/bot-face/**` with the golden files | cc-02 | this PRD |
| F2 Rust engine and FFI | `feat/bot-face-3d-rust` | `crates/goat2-bot-face/**`, new module in `crates/goat2-client-ffi`, workspace manifest, structure docs | cc-06 | this PRD; merges after F1 |
| F3 Web and desktop | `feat/bot-face-3d-web` | `apps/web/src/face/**`, `apps/web/src/components/goatBot/GoatBotFace.tsx`, `apps/web/src/bot-home/{Face,BotFacePicker,NewBot}.tsx`, `packages/goat2-client/src/shared/botFaceMotion.ts` (eligibility and arbiter), one small typing and send signal in the bot composer, `apps/web/src/onboarding/{WelcomeShell,WelcomePopup}.tsx` and `onboarding.css`, `docs/MOTION.md`, `DESIGN.md`, the design skill | cc-04 | F1 merged |
| F4 iOS | `feat/bot-face-3d-ios` | `apps/mobile-ios/Sources/Features/Bots/Tab/Bot{FaceMotion,DrawnFace}.swift` new files beside them, the state wiring and the call sites listed in 4.3, the first connection screen | mac-studio | F2 merged, iOS Build 26 on goat2, and a library with the new FFI built on mbp-hub |
| F5 Android | `feat/bot-face-3d-android` | `features/bots/tab/Bot{Avatar,AvatarArt}.kt` new files beside them, the state wiring, the call sites listed in 4.3, the first connection screen, the export list in `apps/mobile-android/app/build.gradle.kts` | cc-05, captures on lidge | F2 merged, Android Beta .25 on goat2, and a library with the new FFI built on lidge |

Each lane opens one pull request, gets an independent review (two rounds at most), and reports the exact head commit. The coordinator merges with that commit pinned after Fast CI is green. Native libraries are rebuilt on mbp-hub (iOS) and lidge (Android) for the next build after Build 26 and Beta .25.

## 6. Acceptance

1. Rest art: every state of GOAT and all 16 shapes is within 0.5 percent of today's art, except sleeping, which matches the new sleeping art.
2. Golden: Rust and TypeScript replay every scripted case within 0.01 units and 0.1 degrees.
3. Eyes: at a full look in the inspect move, the leading eye is taller than the other by at least 1.3 times, and the other eye's scale is exactly 1.
4. Outline: over a full spin and flip of every shape, sampled at 60 frames per second, every eye point and the lines between them lie at least 0.25 units inside the body contour of the same frame.
5. Two simulated minutes in every state for every shape give finite numbers, and full turns stay at least 15 s apart.
6. `nextWakeMs()` is above 0 for at least 40 percent of two idle minutes and at least 95 percent of two sleeping minutes after the first 15 s. Skipping frames for the time it returns and advancing frame by frame give the same pose.
7. Each client proves: one moving face per screen, stop when off screen, stop with reduced motion, no frames while the engine rests, light and dark captures at 24, 40 and 140 units, and a short recording of idle, working, finished and a drag.
8. First run: every step of 3.6 is recorded on web, the first connection screen on iOS and Android, each also with reduced motion. Keyboard focus and the existing welcome tests are unchanged.
9. The budgets in 4.5 are measured on a real client build. Anything not run is listed as NOT RUN.

## 7. Risks

| Risk | Handling |
|---|---|
| Motion distracts during long work | Longer pauses after 60 s, full turns at most every 15 s, one moving face per screen |
| Drawing each frame costs more than transforms | Canvas on web, sleep between moves, 30 frames per second below hero size, measured budgets |
| The two engines drift | Shared data, golden file, parity check in CI |
| Native release timing | Starts after Build 26 and Beta .25. Does not hold them |
| Similar products | Behaviour was studied by watching and measuring. No code, path data or artwork from other products is used. The headbutt and ear motion are GOAT's own |

Undo: each client PR can be reverted alone. The old motion file stays until all clients have switched.
