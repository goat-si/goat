# Bot Motion & Live Orbs Specification

> **Status:** **2026-12-18 Recessed Precision Canon** — Owner-locked specification shipped on `goat2` (`#6234`, `#6249`, `#6260`, `#6277`, and Wave 3C offscreen orb pause gate). Supersedes the 2026-11-29 `FACE FINAL` static-head / flat-fill rule.
> **Applies to:** `packages/goat2-client/src/shared/{botFaceHead.ts,botFaceMotion.ts}`, `packages/client-runtime/src/goatBot/{face.ts,faceHead.ts,faceMotion.ts}`, `packages/bot-face/src/shapes.ts`, `apps/web/src/components/goatBot/GoatBotFace.tsx`, `apps/web/src/face/`, `apps/mobile/src/features/goat-bot/GoatBotFace.tsx`, `apps/web/src/voice/{LiveVoiceOrbCanvas.tsx,liveVoiceOrb.css,orbMotion.ts,liveVoiceStateMachine.ts}`, and `apps/mobile/src/features/voice-input/LivePresenceOrb.tsx`.

> `apps/mobile/` paths below refer to the archived React Native app (tag `archive-rn-mobile-legacy-20261223`).

---

## 1. Unified Seamless Obsidian 3D GOAT Bot

### 1.1 Identity & 2D Boundary (Owner Locked)

- **Zero Medallion Backing:** Never draw a circle, plate, ring, or medallion behind any bot face anywhere inside the app.
- **2D Brand Assets Stay 2D:** The macOS/desktop App Icon (`assets/goat2/app-icon-macos.svg`) and Brand Mark (`packages/shared/src/goatMark.ts`) remain strictly **2D** — do not 3D-fy them.
- **Member Bots:** Each member bot draws its own silhouette from `@goat2/bot-face` (`packages/bot-face/src/shapes.ts`, 16 shapes, 11 colours) in the shared `2 2 20 20` viewBox with white eyes at the shape's eye centres, no horns/tuft/snout, and no backing plate.

### 1.2 Seamless Contour & Matte Velvet Material (`FE-GRADIENT-02` Avatar Exemption)

- **Single Union Contour (`GOAT_BOT_UNIFIED_CONTOUR`):** Merge the dome, left/right ears, and left/right horns into one continuous closed silhouette path on `viewBox="2 2 20 20"` (zero visible seam between ears and head, **0px outer border stroke**). Keep `GOAT_BOT_HEAD_PATH` exported for backward compatibility in Phase 13.
- **Pure Obsidian (Light) / Porcelain (Dark) Material — Zero CSS `filter`, Zero Muddy Blue-Gray:**

| Layer / Size Tier | Light (Matte Obsidian) | Dark (Clean Porcelain) | Notes |
|---|---|---|---|
| **Flat Solid (`<= 20px`: rail, compact rows)** | `#0B0C0E` | `#F2F3F6` | Single solid fill for crisp sub-pixel legibility |
| **L1 Velvet Dome (`>= 28px`: radial gradient `cx=38% cy=30% r=68% fx=36% fy=26%`)** | `#2B2D32` (0%) -> `#121316` (48%) -> `#08090B` / `#0A0B0D` core (100%) | `#FFFFFF` (0%) -> `#F1F2F5` (48%) -> `#D3D7E0` (100%) | Static SVG `<radialGradient>`; zero CSS `filter` |
| **L2 Lower Ambient Sheen (`>= 28px`: `cx=62% cy=86% r=54%`)** | `rgb(255 255 255 / 0.06)` -> `transparent` | `rgb(255 255 255 / 0.45)` -> `transparent` | Subtle depth cue only; zero outer outline stroke |
| **L0 Ground Contact Ellipse (`>= 56px` hero only)** | `rgb(0 0 0 / 0.14)` -> `transparent` | `rgb(0 0 0 / 0.48)` -> `transparent` | Soft grounding shadow under hero figure only |
| **Eyes Layer (`--g3d-eye`)** | `#FFFFFF` | `#0E1014` | Independent left/right compositor layers (`§2`) |

- **Needs-You Dot Ring:** Uses `--face-surface` bound to the parent surface (never hardcoded white) so the cutout ring matches rail, sidebar, selected keycap, and canvas.

---

## 2. Grok-Style Unit-Sphere Eye Projection & Body Motion

> **Baseline Delta (`origin/goat2` `ec9365eff2d`):** `apps/web/src/components/goatBot/GoatBotFace.tsx:46-67` already runs compositor-only WAAPI body + eyes transforms, but currently renders both eyes in one shared `<span data-face-eyes>` layer. Phase 14 splits the eyes into independent compositor layers (`eye-l`, `eye-r`) to enable true spherical perspective foreshortening.

### 2.1 Spherical Projection Math (`cos(λ) / cos(λ₀)`)

On the `viewBox="2 2 20 20"` head centered at `(12, 12.4)` with resting eye centers at `LEFT = (8.9, 12.4)` and `RIGHT = (15.1, 12.4)` (half-separation `x₀ = 3.1` SVG units):

- **Locked Reference Geometry:** Base eye longitude **`λ₀ = 26°`**, effective projection sphere radius **`R = x₀ / sin(λ₀) = 3.1 / sin(26°) ≈ 7.07` SVG units**. (Using the naive viewBox radius `10` yields only `1.046×` / `0.781×` and fails the perspective target; `λ₀ = 26°` and `R ≈ 7.07` are binding.)
- **Horizontal Gaze Turn `Δψ`:** Each eye sits at resting longitude `λ_L0 = -λ₀` and `λ_R0 = +λ₀`. Turning gaze by `Δψ` shifts each eye to `λ = λ_i0 + Δψ`, producing:
  - Horizontal displacement (smooth spherical convergence): `Δx_i = R · (sin(λ_i0 + Δψ) - sin(λ_i0))`
  - Horizontal perspective width scale (exponential-map foreshortening): `scaleX_i = cos(λ_i0 + Δψ) / cos(λ₀)`
- **Verified Target Ratios:**
  - At `Δψ = +24°` (gazing right): near (left) eye crosses near the front pole (`λ = -2°`) and **naturally enlarges to `scaleX ≈ 1.112×`** while advancing further than the far eye; far (right) eye (`λ = +50°`) **narrows to `scaleX ≈ 0.715×`**.
  - At `Δψ = +26°` (full right scan): near eye reaches pole (`λ = 0°`, `scaleX ≈ 1.113×`), far eye (`λ = +52°`) narrows to `scaleX ≈ 0.685×` (`~0.69×–0.72×` operating band).
- **Independent Eye Layers Required:** Left (`transform-origin: 8.9px 12.4px`) and right (`transform-origin: 15.1px 12.4px`) eyes animate on separate compositor-only layers (`transform` / `opacity` only; zero layout, paint, or CSS `filter`).
- **Subtle Body Coupling:** The head wrapper (`transform-origin: 50% 58%`–`62%`) may apply bounded compositor-only `translate3d` / `rotate` (`<= ±3.2°`) / `scale` (`working` subtle breath `1 -> 1.015`) synchronized with eye gaze, superseding the old "head never moves" rule while keeping zero jitter.

### 2.2 Bot States: Shipped Baselines (`origin/goat2` `ec9365eff2d`) vs. Phase 14 Targets

Shared head art and motion curves live in `packages/goat2-client/src/shared/{botFaceHead.ts,botFaceMotion.ts}`; state hold timings (`FACE_HOLD_MS = 1.2s`, `FINISHED_MS = 4s`, `SLEEP_AFTER_MS = 2h`) live in `packages/client-runtime/src/goatBot/face.ts:42-44`:

| State | When (`goatBotFace`) | Eyes / Pose | Shipped Baseline (`botFaceMotion.ts`) & Phase 14 Target |
|---|---|---|---|
| `waiting` | Open ask or worker needs you | One open, one bent shut + `--signal-needs` dot | Shipped: attentive perk-up & tilt (`3.4s` cycle). Phase 14: dot enters `160ms`. |
| `failed` | Last run failed, nothing newer | Crossed strokes | Still (`priority = 0`). |
| `reading` | Person's message is newest | Lowered capsules | Shipped: horizontal/vertical scan + head tilt (`2.8s` cycle). Phase 14: spherical left-right scan (`2.8s`, near eye `~1.11×`, far eye `~0.69–0.70×`). |
| `working` | Bot thread or worker running | Narrowed focused eyes | Shipped: seeded variants (`3.0s` / `3.2s` cycle, `botFaceMotion.ts:122,146`). Phase 14: spherical gaze + blink + subtle body breath `1 -> 1.015` (`3.0–3.8s` cycle). |
| `connecting` *(Phase 14 target)* | Waiting on provider handshake | Half-lid (`scaleY 0.42`, `opacity 0.72`) | Phase 14 target: still (`Waiting for <provider>`). |
| `finished` | Run just completed (`4s` window) | Happy arcs | Shipped: joyful bounce (`2.2s` cycle). Phase 14: `280ms` spring settle, then `idle`. |
| `idle` | Otherwise | Open capsules | Shipped: seeded single/double blink + glance (`6.4–7.2s` cycle). |
| `sleeping` | Inactive for 2 hours | Shut lines + `'z'` mark | Shipped: calm slow breathing (`4.8s` cycle). |

### 2.3 Hard Motion Invariants (`INV-10`)

1. **Single-Owner Arbiter (`<= 1` Moving Face Per Runtime Screen):** `createFaceMotionArbiter()` ranks eligible faces by **state priority first** (`faceMotionStatePriority(state) * 10 + FACE_MOTION_RANK`, where `reading`/`working: 3 > waiting`/`finished: 2 > idle`/`sleeping: 1 > failed: 0` and placement `header: 2 > list: 1 > rail: 0`; see `apps/web/src/face/useBotFace.ts:99-108` and `apps/mobile/src/features/goat-bot/useMobileGoatBotFace.ts:137`), then recency, so at most one face animates per runtime screen via WAAPI (`transform` only). Dedicated bot picker/creation previews (`apps/web/src/bot-home/BotFacePicker.tsx:412`, `apps/web/src/bot-home/NewBot.tsx:111`) are the sole explicit `alwaysAnimate` exception (still gated by visibility and reduced motion). Every other face renders its current state still.
2. **Visibility & Reduced Motion:** A face moves only while on-screen (`IntersectionObserver`), window/app is active, and reduced motion is off (`prefers-reduced-motion: reduce` and `html[data-reduced-motion="true"]`). Under reduced motion, static eye art still communicates every state. On web, `idle` and `sleeping` faces are ambient motion and stand still while the page rests (20 s without input or a change on screen, `html[data-motion-rest="true"]`); every other state keeps moving until the page rests **and** another window has the focus (`apps/web/src/motion/motionRest.ts`).
3. **Mobile Native Animated Contract (Bot Faces):** `apps/mobile/src/features/goat-bot/GoatBotFace.tsx` preserves **Native `Animated`** gated by `useAppActive + focus + visible + !reducedMotion`. Never introduce Reanimated infinite loops on bot faces.
4. **State-Change Fade:** A state transition fades in over `150ms` (never on initial mount).
5. **No Spinner Beside a Face:** A working face is the activity signal; never render a loading spinner or pulsing typing dots next to a face.

---

## 3. Live Voice Orbs — Sculpted Velvet Acoustic Sphere (Phase 14 Target)

Target files: `apps/web/src/voice/{LiveVoiceOrbCanvas.tsx,liveVoiceOrb.css,orbMotion.ts,liveVoiceStateMachine.ts}` and `apps/mobile/src/features/voice-input/LivePresenceOrb.tsx`.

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
