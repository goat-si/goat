# Bot Motion & Live Orbs Specification

> **Status:** **2026-12-18 Recessed Precision Canon** — Owner-locked specification shipped on `goat2` (`#6234`, `#6249`, `#6260`, `#6277`, and Wave 3C offscreen orb pause gate). Supersedes the 2026-11-29 `FACE FINAL` static-head / flat-fill rule. Section 2 was rewritten on 2026-12-23 for the 3D face engine.
> **Applies to:** `packages/goat2-client/src/shared/{botFaceHead.ts,botFaceMotion.ts}`, `packages/goat2-client/runtime/goatBot/face.ts`, `packages/bot-face/src/shapes.ts`, `packages/bot-face/{src/engine/,rig/}`, `apps/web/src/components/goatBot/GoatBotFace.tsx`, `apps/web/src/face/`, `apps/web/src/onboarding/welcomeFace.ts`, `crates/goat2-bot-face/`, `apps/mobile-ios/Sources/Features/Bots/Tab/`, `apps/mobile-android/app/src/main/java/si/goat/mobile/features/bots/face/`, `apps/web/src/voice/{LiveVoiceOrbCanvas.tsx,liveVoiceOrb.css,orbMotion.ts,liveVoiceStateMachine.ts}`, and `apps/mobile-ios/Sources/Features/Voice/LiveVoiceV2OverlayView.swift`.

> `LivePresenceOrb.tsx` and the mobile state names in §3.2 come from the archived React Native app (tag `archive-rn-mobile-legacy-20261223`).

---

## 1. Unified Seamless Obsidian 3D GOAT Bot

### 1.1 Identity & 2D Boundary (Owner Locked)

- **Zero Medallion Backing:** Never draw a circle, plate, ring, or medallion behind any bot face anywhere inside the app.
- **2D Brand Assets Stay 2D:** The macOS/desktop App Icon (`assets/goat2/app-icon-macos.svg`) and Brand Mark (`packages/goat2-client/src/shared/goatMark.ts`) remain strictly **2D** — do not 3D-fy them.
- **Member Bots:** Each member bot draws its own silhouette from `@goat2/bot-face` (`packages/bot-face/src/shapes.ts`, 16 shapes, 11 colours) in the shared `2 2 20 20` viewBox with white eyes at the shape's eye centres, no horns/tuft/snout, and no backing plate.

### 1.2 Seamless Contour & Matte Velvet Material (`FE-GRADIENT-02` Avatar Exemption)

- **Single Union Contour (`GOAT_BOT_UNIFIED_CONTOUR`), still faces:** Merge the dome, left/right ears, and left/right horns into one continuous closed silhouette path on `viewBox="2 2 20 20"` (zero visible seam between ears and head, **0px outer border stroke**).
- **Pure Obsidian (Light) / Porcelain (Dark) Material — Zero CSS `filter`, Zero Muddy Blue-Gray:**

| Layer / Size Tier | Light (Matte Obsidian) | Dark (Clean Porcelain) | Notes |
|---|---|---|---|
| **Flat Solid (`<= 20px`: rail, compact rows)** | `#0B0C0E` | `#F2F3F6` | Single solid fill for crisp sub-pixel legibility |
| **L1 Velvet Dome (`>= 28px`: radial gradient `cx=38% cy=30% r=68% fx=36% fy=26%`)** | `#2B2D32` (0%) -> `#121316` (48%) -> `#08090B` / `#0A0B0D` core (100%) | `#FFFFFF` (0%) -> `#F1F2F5` (48%) -> `#D3D7E0` (100%) | Static SVG `<radialGradient>`; zero CSS `filter` |
| **L2 Lower Ambient Sheen (`>= 28px`: `cx=62% cy=86% r=54%`)** | `rgb(255 255 255 / 0.06)` -> `transparent` | `rgb(255 255 255 / 0.45)` -> `transparent` | Subtle depth cue only; zero outer outline stroke |
| **L0 Ground Contact Ellipse (`>= 56px` hero only)** | `rgb(0 0 0 / 0.14)` -> `transparent` | `rgb(0 0 0 / 0.48)` -> `transparent` | Soft grounding shadow under hero figure only |
| **Eyes Layer (`--g3d-eye`)** | `#FFFFFF` | `#0E1014` | Same colour still and moving (`§2`) |

- **Needs-You Dot Ring:** Uses `--face-surface` bound to the parent surface (never hardcoded white) so the cutout ring matches rail, sidebar, selected keycap, and canvas.

---

## 2. The 3D Face and How It Moves

One engine turns a bot's state and the person's touch into a 3D face, for GOAT and all 16 member shapes. Its data is `packages/bot-face/rig/face-rig.json`, the TypeScript engine is `packages/bot-face/src/engine/`, and the contract is [the PRD](design/2026-12-23-bot-face-3d-prd.md). Web and desktop use it. The iOS and Android apps draw the same faces with the Rust engine `crates/goat2-bot-face`, which reads the same data.

### 2.1 Head and Eyes

- **The head turns.** It may spin, flip, nod and roll without a limit on the angle. GOAT's horns and ears are solid parts that pass in front of the head and behind it. A member shape is a puffed-up outline that narrows as it turns and shows its mirrored back.
- **The eyes lie on a ball.** They move first and the head follows about 0.2 s later. Turned away they pass the edge and disappear. They end 0.36 units inside the outline, so the head keeps a rim of its own colour all around them. Where the outline is steep or notched the rim is narrower. The least is 0.17 units, on the cat dragged to look far up or down (`packages/bot-face/test/engine.test.ts`).
- **Eye size.** A small glance keeps the eye's shape. In an inspect move long eyes become round, and only the eye on the side the bot looks toward grows, up to 1.4 times. Winking, sad, happy and sleeping eyes never change size.
- **Mouth.** It lies on the same ball. On the star, the clover, the cat, the flower, the pebble and the ghost it moves up a little as the bot looks down (`mouthLift` in the rig), because the star's small ball would squeeze a frown flat and the others have little room below the mouth. The clover's face also stands higher in reading, working and failed (`SHAPE_RISE` in `packages/bot-face/src/engine/still.ts`, `rise` in the rig), eyes and mouth together, because a look to the side would take the mouth over a notch beside the stem. The rise is one number for the whole state, so the face does not go up and down with its looks. The still picture has it too, so a face starts to move from the height it stood at. It eases in and out when the state changes. In hops, headbutts and full turns the mouth may pass the edge like the eyes.
- **Outline.** The still face is one joined contour. The moving face is drawn as layers in the order back, body, eyes, front, near, and one fill joins them without a gap. Each horn and each ear is a row of balls that touches both sides of the drawn outline, with a piece around every two neighbours. An ear bends like a spine, step by step from the head, so its outer side stays a round curve. At rest its edge follows the approved outline within 0.07 units (`packages/bot-face/test/ears.test.ts`).
- **Light.** The dome gradient and the lower sheen are placed once in face units and shared by the layers. The sheen is never painted over the eyes. `--g3d-near` tints a horn or ear that comes close.
- **Nearly black bodies.** A body darker than about #303030 would lose its outline on a dark page. In dark it gets light on its edge (`--g3d-edge`), a gradient from the middle of its box, in the still face and on the canvas. The colour stays the person's, and in light nothing changes. There is no outline stroke.

### 2.2 States

State timings (`FACE_HOLD_MS = 1.2s`, `FINISHED_MS = 4s`, `SLEEP_AFTER_MS = 2h`) live in `packages/goat2-client/runtime/goatBot/face.ts`.

| State | When (`goatBotFace`) | What it does |
|---|---|---|
| `waiting` | Open ask or worker needs you | Hops once to call, or nods when the last move was a big one, then tilts, nods and now and then nudges with a headbutt. Carries the `--signal-needs` dot, which stays in place while the head moves |
| `failed` | Last run failed, nothing newer | Ears droop and the head goes down with one slow shake, then it is still |
| `reading` | Person's message is newest | Reads a line in four steps and drops to the next |
| `working` | Bot thread or worker running | Looks around, inspects, tilts, nods. Now and then a headbutt, a hop, a flip or a spin, each about as often |
| `connecting` | Waiting on provider handshake | Half-closed eyes, still |
| `finished` | Run just completed (`4s` window) | Celebrates in one of five ways, never the same twice in a row: hop and spin, flip and nod, hop and headbutt, two hops, or nod and hop. Within 15 s of a full turn it picks one without a turn |
| `idle` | Otherwise | Glances, looks up, inspects, flicks an ear. Now and then a nod, a head shake, a hop or a headbutt. Completely still between moves. On iOS and Android an idle face also rests for good after 60 s without a touch or news: it ends its move, comes back to its still picture and stops there. A touch anywhere on the screen, a return to the tab, a new message or work starts it again (`BotFaceMotionView.swift`, `BotFaceMotion.kt`) |
| `sleeping` | Inactive for 2 hours | Closed lids that curve down, head tilted and lowered, ears hanging. It breathes twice, then rests and stirs about once a minute. No z mark |

- Moves come from a shuffled bag, so no move repeats back to back, also not the one a state opens with or a person asks for. Two big ones (spin, flip, headbutt, hop) never follow each other without a small one between them. A celebration is the exception: its first move may follow a big one or repeat the last move, and it may hold two big ones. The native apps seed it with the bot id. On web a face starts anew when the page wakes, when it wins the slot back and when it scrolls into view, so every start takes another seed (`apps/web/src/face/startSeeds.ts`), one that brings a working bot no full turn in the first 8 s.
- A member bot has no horns. Its headbutt is a bump: the body draws back, lunges at the person and springs back.
- By itself a face makes at most one full turn in 15 s. A new engine does not know of a turn before its start. After 60 s in one state pauses get three times longer, in `working` eight times.
- A state change swaps the eyes inside a blink. There is no fade.

| Rendered size | Behaviour | Frames per second |
|---|---|---|
| Up to 20 px | Still, one flat colour, with the edge light on a nearly black body in dark | 0 |
| 21 to 27 px | Eyes, blinks and small head turns. A full turn becomes a nod | 30 |
| 28 to 55 px | Every state, no touch | 30 |
| 56 px and up (hero) | Everything, with the ground shadow and touch | 60 |

**Touch, hero size only.** A pointer nearby draws the bot's look, and over the face the eyes become round. A click plays a random nod, hop, spin, flip, headbutt or head shake, never the last one again, and four quick ones make it dizzy. A drag turns the head. Typing in the bot's composer makes it look at the text, and sending makes it nod if it is still on screen. A face inside a button or link keeps that control's click and cannot be dragged. An upward or downward swipe scrolls the page.

**First run.** In the welcome flow GOAT is the guide (`apps/web/src/onboarding/welcomeFace.ts`). It wakes up, looks at the field or list of the step, and nods or hops when something is done. A step never waits for a move, and buttons work from the first frame.

### 2.3 Hard Motion Invariants (`INV-10`)

1. **One moving face per screen.** `createFaceMotionArbiter()` ranks faces by state first (`faceMotionStatePriority(state) * 10 + FACE_MOTION_RANK`: `reading`/`working` 3, `waiting`/`finished` and a run that has just failed 2, `idle`/`sleeping` 1, an old failure 0. Place: `header` 2, `list` 1, `rail` 0. The guide of the welcome flow goes before every face behind its dialog), then by the most recent start. A face under the person's hand goes first until 3 s after the last input, then gives the slot back. The large preview in the face picker has the guide's place, so it goes before every other face, and no face moves outside the one slot. While a dialog is open every face behind it rests, also when the dialog shows none. With several open dialogs the last one opened counts (`apps/web/src/face/openDialog.ts`).
2. **When a face stops.** No frames and no timers off screen, in a hidden tab or background app, or with reduced motion (`prefers-reduced-motion: reduce` and `html[data-reduced-motion="true"]`). No frames while the engine rests between moves: one timer wakes it. With reduced motion every state shows its rest picture. On web, `idle` and `sleeping` faces are ambient motion and also stop while the page rests (20 s without input or a change on screen, `html[data-motion-rest="true"]`). Every other state keeps moving until the page rests **and** another window has the focus (`apps/web/src/motion/motionRest.ts`). A face that stops this way fades to its still picture, because the rest can last for hours, and starts again from it when the page wakes.
3. **Still faces are plain SVG.** They never create an engine. On web the engine and its data load in their own worker chunk after the first paint, when a face first has to move. Until then, and whenever that fails, the still face is shown. The still sleeping face is generated from the engine (`apps/web/scripts/build-sleep-art.ts`), so nothing jumps when a face starts to move.
4. **Off the main thread.** The moving face draws on a canvas in a worker (`apps/web/src/face/face.worker.ts`). It never re-renders React per frame, and a frame that would look the same is not drawn. When the browser loses the canvas, the still face shows until it is drawn again. This is the one place where motion may repaint instead of moving a compositor layer.
5. **Budgets on web.** Main thread at most 8 ms per second above an empty page for a hero face and 5 ms for a list face, start-up at most 2 KB gzip, the engine chunk at most 25 KB gzip.
6. **No spinner beside a face, no circle behind it, no CSS `filter` on it.** A working face is the activity signal.

---

## 3. Live Voice Orbs — Sculpted Velvet Acoustic Sphere (Phase 14 Target)

Files: `apps/web/src/voice/{LiveVoiceOrbCanvas.tsx,liveVoiceOrb.css,orbMotion.ts,liveVoiceStateMachine.ts}` and, on iOS, `LiveVoiceVelvetOrbView` in `apps/mobile-ios/Sources/Features/Voice/LiveVoiceV2OverlayView.swift`.

### 3.1 Visual Material Replacement

Replace the legacy 3-circle flat bullseye (`◎` opaque disc + two translucent concentric inner circles) and generic spinning dashed SVG rings (`stroke-dasharray: 0.01 2` / `1.4 1`) with a **Sculpted Velvet Acoustic Sphere** sharing the GOAT Bot's obsidian/porcelain material:

- **Core Sphere:** Circular radial velvet gradient (`115% 115% at 34% 26%`, `--g3d-velvet-hi` -> `--g3d-velvet-mid` -> `--g3d-velvet-core`) with soft internal lumen specular highlight (zero outer border stroke, zero CSS `filter` blur).
- **Inner-Rim Orbital Light Sweep (Transient States):** Single clean masked conic-gradient sweep (`2px` inner rim) rotating on the compositor (`transform: rotate(360deg)`). Zero dashed dots, zero jagged segmented rings.
- **Acoustic Modulation:**
  - `user_speaking`: Soft concentric velvet ripple expanding outward behind the nearly still sphere (`transform: scale` + `opacity`) driven by `inputLevel` / `inputBands.high`.
  - `assistant_speaking`: Harmonic 4-bar inner acoustic equalizer / organic lobe modulation inside the sphere (`--g3d-eye` ink) + subtle sphere scale response driven by `outputLevel` / `outputBands.low`.

### 3.2 Complete State Matrix (Web 13 States + Mobile 11 States)

Every state pairs an accessible text label and glyph where applicable (never color alone; `Needs your OK` remains an overlay):

| Web State (`LiveVoiceOrbVisualState`) | Mobile State (`LiveVisualState`) | Sculpted Velvet Sphere Presentation |
|---|---|---|
| `listening` | `listening` | Calm resting velvet sphere with gentle breathing core (`scale 1 -> 1.035`, `3.4s`, compositor-only; stops under reduced motion) |
| `user_speaking` | `user` | Nearly still core (`scale ~1.02`) + soft outward concentric velvet ripple following `inputLevel` |
| `assistant_speaking` | `speaking` | Core + harmonic inner acoustic bars / organic lobe modulation driven by `outputLevel` & `outputBands.low` |
| `connecting` | `connecting` | Slightly recessed core (`0.90×`) + single clean inner-rim orbital light sweep (`1.2–1.6s`) |
| `thinking` | `thinking` | Slightly recessed core (`0.90×`) + calm inner-rim orbital light sweep (replaces dotted ring) |
| `working` | `working` | Slightly recessed core (`0.90×`) + steady inner-rim orbital light sweep (replaces dual-arc spinner) |
| `reconnecting` | `reconnecting` | Dimmed core (`opacity 0.5–0.72`) + slowed inner-rim orbital sweep (replaces pulsing dashed ring) |
| `switching` | *(web-only)* | Slightly recessed core (`0.90×`) + single inner-rim orbital sweep |
| `interrupted` | `interrupted` | Brief tactile contraction (`scale 0.86`) via damped spring (`ORB_SPRING_REST`), then settles |
| `muted` | `muted` | Dimmed velvet core (`opacity 0.5–0.72`) + crisp `micOff` glyph (`--g3d-eye`, shown at `size >= 24` web / `>= 28` mobile) |
| `error` | `error` | Still velvet core + crisp `alert` glyph (`--g3d-eye`) |
| `setup_needed` | *(web-only)* | Still velvet core + crisp `alert` glyph (`--g3d-eye`) |
| `ended` | *(web-only)* | Dimmed still velvet core (`opacity 0.5`), zero animation |
| *(mobile-only)* | `consent` | Calm static velvet sphere awaiting call confirmation (`Start live voice`; respects `needsYou` pairing once confirmed) |

### 3.3 Performance, Silence-Stop & Reduced-Motion Invariants

1. **Preserve the `450ms` Silence-Stop Loop (Web):** Keep `LiveVoiceOrbCanvas.tsx`'s exact power-saving loop (`SILENCE_LEVEL = 0.02`, stopping `requestAnimationFrame` only once audio stays below `0.02` for `>= 450ms` (`SILENCE_STOP_MS = 450`) **and** all springs are settled via `springSettled`; `WAKE_CHECK_MS = 120` wake poll in audible states; `METER_FRESH_MS = 200` meter latch refresh; damped springs `ORB_SPRING_SPEECH` / `ORB_SPRING_REST` in `orbMotion.ts`). Never run an unbounded 60fps `requestAnimationFrame` loop during silence or when `document.visibilityState !== "visible"`.
2. **Reduced-Motion Stillness (Web & Mobile):** Both OS `prefers-reduced-motion: reduce` and GOAT's `html[data-reduced-motion="true"]` (and mobile `animate === false` on resume/reduced motion) stop all orbital sweeps, breathing, ripples, and audio-driven visual motion, cancelling active state-gated repeat animations (`cancelAnimation` on `LivePresenceOrb.tsx:169-170`) and snapping to a clear static pose. Phase 14 audits `LivePresenceOrb.tsx`'s transient orbital sweep so it stays strictly state-gated and stops immediately on state exit or `animate === false`.
3. **Offscreen Pause Gate (Web, Wave 3C):** `LiveVoiceOrbCanvas.tsx` observes its root with `IntersectionObserver` and toggles `data-orb-paused` while offscreen or when `document.visibilityState !== "visible"`, stopping `requestAnimationFrame` + wake timers and setting `animation-play-state: paused` on `.goat2-live-orb-core` and `.goat2-live-orb-ring` (0% GPU/CPU offscreen). Active hands-free calls are **never** paused by 20s idle `data-motion-rest`; re-entering the viewport immediately refreshes the audio meter latch and resumes smoothly.
4. **Compositor-Only Motion & Discrete Stepped Sidebar Ring:** Every continuous animation uses GPU compositor `transform` and `opacity` only (zero `backdrop-filter`, zero `box-shadow` transitions, zero `transition-all`, zero standing `will-change`, zero layout thrash). Running sidebar thread indicators step discretely via one shared timer at `80ms` (`SIDEBAR_SPINNER_STEP_MS = 80`, `12` × `30°` steps = `960ms` full rotation in shared phase) with zero compositor layers. They keep stepping while the window has the focus, and stop once the page rests and another window has it. Streamed text does not put off the rest of an unfocused window.

---

## 4. Overlays: Dialogs, the Command Palette, Popovers, Menus and Tooltips

Rules in `apps/web/src/popup/popupPolish.css`.

1. **They close at once, without a fade.** This holds for everything that takes the focus: dialogs, alert dialogs, the command palette, popovers and menus. Base UI gives the focus back only after the closing motion has ended. With a fade of 150 to 200 ms the first letters typed after Escape went into the closing window and were lost, and a lost letter is worse than a missing fade.
2. **A closing fade is only allowed when the focus does not wait for it.** The focus has to be back within two frames (about 30 ms), as it is now, and the old layer may fade only as a picture: no focus, no pointer, hidden from screen readers.
3. **They open with one timing.** `--goat2-overlay-duration` (160 ms) and `--goat2-overlay-ease` for dialogs, the palette, popups at an anchor, tooltips and hover cards. Only `transform` and `opacity` move. A popup at an anchor starts 2px on the side of the control that opened it, a dialog and the palette in the middle.
4. **Reduce Motion.** With the system setting or the app's own switch (`html[data-reduced-motion="true"]`) nothing slides or scales. Motion that a script starts asks `prefersReducedMotion()` in `apps/web/src/lib/reducedMotion.ts`, which reads both.
