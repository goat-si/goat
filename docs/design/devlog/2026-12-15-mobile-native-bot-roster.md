# Native Bot Home roster on iOS and Android

## Goal

The live Bot Home list on the Bots tab (the pinned face grid and the member rows below it) draws with
native views: UIKit on iOS and Android views on Android. Rows, pin order, taps, pin and unpin, Show more,
the needs-you dot, status lines, avatars (photo, preset face, emoji or initial, drawn GOAT face), light and
dark, text scale, compact and split widths and localized accessibility stay as they are today, and the first
populated frame is measured on the device. React Native keeps the screen around the list (header, machine
pill, connection strip, pairing card, sheets) and owns every decision: the native view draws what it is given
and reports taps.

Phase: B (build). Plan review round 2 approved; the coordinator granted B and approved the goat-bot additions
below (2026-12-15).

## Baseline & Audit Evidence

Baseline `b64506f7a36` (`origin/goat2`, includes #6074 and #6063), read on 2026-12-15. Inferred from reading
code unless marked observed.

- **Today's list.** `apps/mobile/src/features/workspace/BotsTabScreen.tsx` renders the grid and rows as React
  Native views inside one `ScrollView` (`:682-861`): `PinnedBotFace` (`:289-348`), `BotRow` (`:350-409`),
  `RosterFace` with the needs-you dot (`:261-286`), `MainBotFace` with its own face subscription (`:250-259`).
  Each row runs `useBotStatus` (`:201-232`): its conversation shell (`useBotRowShell`), owned asks and the
  minute clock give needs-you, working and the subtitle.
- **Pin order** (`:523-557`): main first, then pinned members in roster order (filtered by saved pins per
  computer or the first three), capped at six; unpinned rows collapse to six behind Show more. Pin and unpin
  write through `setMobileBotPinnedIds` (`:541-553`).
- **Tap routing and checks** (`:505-521`): a member without a session while the roster has an error shows an
  alert; otherwise `selectDetail("GoatBot", { botId, rosterEnvironmentId? })`. New-bot permission checks
  (`:587-609`) belong to the header `+` and stay in React Native.
- **8/10 state.** The connection strip (`:780-821`) explains a Home that is waiting while 8 of 10 machines are
  online (tests `BotsTabScreen.test.tsx:540-600`). It stays a React Native view below the native list.
- **Avatars (#6063).** `MobileBotProfileAvatar` -> `GoatBotFaceAvatar` (`apps/mobile/src/features/goat-bot/GoatBotFace.tsx:289-405`)
  picks, in order: a resolved image (only `file://` or `data:image/`, `mobileBotAvatarPath.ts:4-13`; host paths
  resolve over Pen into the local media cache, `useMobileBotAvatarUri.ts:7-22`, `lib/environmentMediaUri.ts:74-146`,
  loaded lazily so the startup graph stays free of the Pen tunnel), a preset shape (`MobileBotFacePreset.tsx:247-314`,
  eyes from the private `memberStateEyes`), an emoji or initial on the bot's colour (`goatBotPicture`,
  `goatBotSleepingAccent`), else the drawn GOAT head at 0.86 of the circle (`goatBotHeadArt`). A ring shows the
  state; a failed image falls back to the next kind and recomputes the container (radius, fill, hairline
  inset, ring, dimming). Roster faces are still (no eye motion); members are always `idle`, only the main face
  follows `useMobileGoatBotFace`.
- **First populated.** `useMobileBotRoster` returns no rows while it loads and can show a main entry with no
  profile (`useMobileBotRoster.ts:198-206`); a default GOAT face does not count as populated
  (`docs/design/devlog/2026-12-15-mobile-bot-first-screen.md`, "What counts").
- **Native precedent.** `apps/mobile/modules/goat-thread-feed` (#6066): separate Expo module, theme payload
  resolved in JS (`src/theme.ts`), a linked check at first render (`src/native/goatThreadFeedLinked.ts`) with a
  React Native fallback, Swift compiled for the simulator SDK and run on Mac Catalyst (`tests/run-ios.sh`),
  Robolectric for Kotlin. Observed: expo-modules-autolinking 58.0.13 searches `./modules` by default
  (`build/commands/autolinkingOptions.js:201`), so the module needs no `package.json` dependency.
- **Sizing.** expo-modules-core 58.0.22: the view's state height overrides the Yoga height after props
  (`common/cpp/fabric/ExpoViewComponentDescriptor.h:80-90`) but never `minHeight`; Android's
  `ShadowNodeProxy.setStyleSize` takes dp, flushes in pre-draw and drops updates before the state wrapper
  exists; `ExpoView.shouldUseAndroidLayout` defaults to false (`scripts/lib/ratchet-android-expoview.ts`).
- **Ratchets.** `scripts/frontend-layer-allowlist.json:501,695` freezes `BotsTabScreen.tsx` at 8 deep imports
  into `features/goat-bot` and the `workspace -> goat-bot` cycle at 18 import sites; a new workspace file may
  add none. `apps/mobile/modules/**` is kit (L2) and may import `@goat2/*` packages, never a feature.
  `BotsTabScreen.tsx` is 893 lines under the 1,000-line mobile ratchet.
- **GOAT 1.** v1 `916b5ccc1b2` drew the roster in React Native (`apps/mobile/src/features/goat-bot/MobileBotRosterView.tsx`)
  and had no native list module. Its rows also had long-press menus, moving main eyes, live member faces and
  hidden/deleted sections (`:154-166,250-353,419-493`), which GOAT 2's Bot Home dropped before this lane; this
  lane keeps GOAT 2's current behaviour. v1 drew emoji only (`:218,454`); photos came with #6063.
- **Freeze guard.** `apps/mobile/src/freezeGuard.test.ts` lists every native Function/AsyncFunction under
  `apps/mobile/modules`. The view has props and events only, so it needs no entry.

## Plan

### Shape

One new Expo module, `apps/mobile/modules/goat-bot-roster` (view `GoatBotRosterView`). The view is a
non-scrolling block that replaces the grid and the rows inside the existing `ScrollView` (no nested
scrolling). The roster is small (at most 6 pinned, 6 collapsed rows, all rows only after Show more), so the
view keeps one subview per bot id with manual layout; no recycler.

Sizing: JS passes an estimated `height` (never `minHeight`) computed from the same layout constants and the
font scale. The view measures itself for its width and text size and calls `setStyleSize(nil, h)`, which
replaces that height in Yoga, on every change that moves it: new model, width (rotation, iPad split, compact
and regular), Dynamic Type / font scale (iOS `traitCollectionDidChange`, Android `onConfigurationChanged`),
and again after attach (iOS when the state exists, Android `onAttachedToWindow`). Android converts px to dp,
skips changes under 0.5 dp, and sets `shouldUseAndroidLayout = true` with its own `onMeasure`/`onLayout`.

### Where code lives (layer ratchet)

- Module `apps/mobile/modules/goat-bot-roster/src/` (kit): the contract types, the view wrapper with its lazy
  linked check (`requireNativeView` resolved at first render, never at import), the theme payload builder, the
  layout estimate, the section layout (pin order and collapse, used by both paths) and the pin icon path.
- `apps/mobile/src/features/goat-bot/MobileBotRosterNative.tsx` (new, goat-bot feature, approved): a lazy wrapper the
  barrel exports; it `require`s `MobileBotRosterNativeView.tsx` on first render, so app start and every test that
  imports the barrel load nothing new. `MobileBotRosterNativeView.tsx` builds each avatar
  descriptor with the existing helpers (`goatBotPicture`, `goatBotPictureFontSize`, `mobileGoatBotMemberPicture`,
  `mobileBotShape`, `memberStateEyes`, `goatBotSleepingAccent`, `avatarCrop` normalisation), resolves host
  photos through the same lazy `MobileBotAvatarImageBridge` path `GoatBotFaceAvatar` uses (same Pen cache and
  in-flight dedup, so no extra per-row network), resolves theme colours, and renders `GoatBotRosterView` or
  reports that it cannot. Exported through the goat-bot barrel (`index.ts`, one line), which
  `BotsTabScreen.tsx` already imports, so no new import site.
- `BotsTabScreen.tsx` keeps the roster, the pins, the taps and the status lines; the pure status function moves
  to `BotsTabScreen.rosterStatus.ts` (imports only packages and kit; `goatBotPlainLine` is passed in), so both
  paths share it and the screen stays under 1,000 lines.
- Shared one-line edits (approved): `export` on `memberStateEyes` and on `ICON_PATHS` in `MobileBotSvgChips.tsx`.

### Data flow

1. Status without probes: `BotsTabScreen.rosterStatus.ts` builds one derived atom per set of roster session
   refs (an atom family keyed by the refs) that reads every `quietThreadShellAtom`, read through the existing
   `useAtomValueWhileVisible`. The first commit carries every row; one shell change is one roster update; it
   pauses while hidden or backgrounded like today's rows.
2. The main face: a small wrapper in `BotsTabScreen.tsx` calls `useMobileGoatBotFace(null, homeRef)` (the
   import that exists today) and passes the state down, so face changes re-render only the roster.
3. Photos: until a photo resolves the row shows the next avatar kind, as `GoatBotFaceAvatar` does; one roster
   update per photo that arrives.
4. Payload per row: id, kind, section, name, subtitle (tabular), status (needs you / working / plain),
   localized labels, pin affordance, and the avatar descriptor with its failure fallback, including the
   container fields that change on fallback. Colours come from theme tokens through `useResolveClassNames` and
   `themeColorToNativeColor` (the surface colour is converted before `goatBotSleepingAccent`); any missing or
   unparseable colour selects the React Native list.

### Taps

The view emits `onRosterAction` with `kind` (`open`, `pin`, `unpin`, `toggleMore`), `botId` (absent for
`toggleMore`) and `epoch`, an opaque 64-bit token of the structure key (the key itself stays in JS). The epoch changes only with structure: environment, pool owner, roster
membership, pin set, Show more, roster error. Subtitles, faces, photos and the minute clock never change it,
so a tap that crosses a status refresh still lands. JS then checks the action against the current sections
(`open`: the bot is listed; `pin`: unpinned and a slot is free; `unpin`: pinned member; `toggleMore`: more
than six unpinned) and calls the existing `openBotEntry`, `pinMember`, `unpinMember` or `setShowAllBots`. A
dropped action is logged (kind and reason, no names). A delayed dispatch (the event arriving after a
re-render) goes through the same check.

### Safety

The native side gets bot ids, display text, local image URIs, colours and path data. It never sees
environment or session ids, host paths, tokens or Pen state, and it logs counts and reasons only. Images:
`file://` inside the app's caches, tmp, documents or files (standardized path, no `..`, any size as React Native
took it), or `data:image/png|jpeg|webp|gif` (no SVG) under 2 MB; checked, base64-decoded and decoded off the main
thread, downsampled to the avatar with the longest side at most 2048 px (Android also at most 2048x2048 pixels) for
any aspect ratio; a failure uses the fallback descriptor.

### Native drawing and accessibility

- iOS: UIView with manual layout, `RosterAvatarView` with `CAShapeLayer`s and an image layer, and a small SVG
  path-data parser (M L H V C S Q T A Z, absolute and relative) into `CGPath`. System font 500/600 scaled with
  `UIFontMetrics`, tabular digits on subtitles; avatar text never scales and shrinks to fit;
  `chevron.right` as the SF Symbol RN uses on iOS.
- Android: ViewGroup, avatar on `Canvas` with `androidx.core.graphics.PathParser`, chevron and pin from the same
  path data RN draws, sp text.
- Layout copies today's classes, including the localized "Bots" header (`px-5 pb-1`, 13 medium) and the
  section's `mb-4`, the grid's `px-4 pt-3 mb-5` with per-line justify-around and 16 row gap, tiles 31% clamped
  96-112 (one bot: up to 280 with its status), 66 face, the visible "Unpin" pill (36 high, hit slop 6), rows
  64 min high with 34 face, the meta chip with an 8 dot, chevron 12, pin 44x44 (Android hit slop 2), disabled
  at 0.4, Show more 44 high, the GOAT head at 0.86, the preset sleep mark at translate(-4 0) scale(2), the
  ringed accent hairline inset, and the empty grid's padding.
- Accessibility: each tile, row, Unpin, Pin and Show more is one button element with the JS label (status
  included, as today) and disabled state. `bots-pinned-grid` stays a container (not an element) and
  `bots-show-more` a button; rows and tiles carry ids `bots-row-<botId>` / `bots-pinned-<botId>`. As in React
  Native, where a pressable hides its children, the status dot and chips are read through the button's label.

### Fallback (React Native list, only these cases)

- The view is not linked (Expo Go, web, unit tests, an older binary), decided once at first render.
- Preview demo mode (showcase data with `WorkspaceBotGlyph`, not the live roster).
- A theme colour cannot be resolved, or the view reports `onUnsupported` (payload it cannot decode or a path it
  cannot parse): this mount switches to React Native and logs a warning with the reason.

### Measuring the first populated frame

- JS sends `populated: true` only when the roster shows real data: at least one entry with a profile, or a
  settled roster (not loading, not waiting for members, not `membersUnknown`) that has only the main bot.
  The skeleton (`TransitionRows`), an empty roster and a default main face with no profile do not count.
  The payload also says whether rows came from the stored summary or the live list.
- The view stamps the first frame presented after it holds a populated model: iOS in the `CADisplayLink` tick
  after the layout pass that drew those rows, Android in `Choreographer.postFrameCallback` after the draw that
  drew them. It reports `propsToFrameMs` (monotonic: props applied to that frame) and `sinceProcessStartMs`
  (iOS wall clock both ends from `kinfo_proc.p_starttime`; Android `SystemClock.uptimeMillis` against `Process.getStartUptimeMillis`), via
  `os_log` / `Log.i` (tag `GoatBotRoster`, counts only) and the `onFirstPopulatedDisplay` event.
- Fair baseline: the same build with the React Native list forced by an uncommitted measurement patch, where the
  RN grid mounts the module's zero-size frame marker view with the same `populated` rule and the same stamp
  code. Runs: Release Hermes, cold launch into Bots, isolated seeded GOAT Dev host
  (`scripts/mobile-paired-e2e.ts`) with 3 and 12 bots (one photo, one preset, one emoji), 10 runs per path,
  median and p90 of both numbers.

### Slices and proofs

1. B1: module (contract, wrapper, layout, theme), iOS view; JS unit tests; Swift harness (path parser
   including arcs, layout at 320/390/430/744 pt and font scales 1.0/1.4/2.0, accessibility tree, image limits and
   fallback, height reports and dedup, one first-populated stamp only after `populated`, id-stable reuse).
2. B2: Android view; Robolectric tests for the same cases. Pushed for the coordinator to send to lidge.
3. B3: `MobileBotRosterNative.tsx`, `BotsTabScreen` wiring, status atom, epoch and section checks; mounted
   tests with a fake native view (taps, delayed taps, pins, cap, alert, refusal, photo edit, 8/10 strip,
   labels); existing `BotsTabScreen.test.tsx` green on the React Native path; mobile typecheck, changed-file
   lint, React Compiler coverage, startup module graph, `pnpm check:ratchets`, `pnpm check:i18n`.
4. B4: iOS Release Hermes on GOAT Dev iPhone paired to the isolated host, light and dark, large text, React
   Native and native side by side; first-populated numbers. Independent code review before READY.

## Decisions

1. Separate module `goat-bot-roster` (lane, 2026-12-15): own build files and tests, no edits to the shared
   goat-native-controls module files.
2. Non-scrolling self-sized block inside the existing ScrollView (lane, 2026-12-15): keeps the strip, pairing
   card, bottom clearance and demo order and avoids nested scrolling.
3. React Native keeps all routing, pin writes and permission checks; native reports taps (lane, 2026-12-15).
5. Heights and statuses (after plan review round 2 P2): a height request is sent once per measured height and
   frame, and again after a new window or attach, on both platforms (Android's state update has no dedup of its
   own); the native path reads one derived atom per set of session refs, bounded to 8 keys, only on that branch.
6. After code review round 1 (terra xhigh, REQUEST_CHANGES, 2 P1, 3 P2): opaque epoch token; bounded decode for
   any aspect ratio with an out-of-memory guard; VoiceOver order set from the model (`accessibilityElements`);
   no file-size limit on local photos; all photo checks and decoding off the main thread.
4. After plan review round 1 (Neon, gemini-4-neon high, REQUEST_CHANGES, 5 P1): code placed by layer so no
   import site is added; probes replaced by one derived atom; height prop in place of `minHeight`, Android dp,
   dedup and layout opt-in; structural epoch with section checks; `populated` rule and same-build baseline.
   All P2/P3 items folded in above.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_native1215_roster` | native roster lane | module, iOS, Android, wiring | base `b64506f7a36`; see the tip below (2026-12-15) |

## Verification Proofs

- Plan review round 1 on `c43dbe7173`: REQUEST_CHANGES, 5 P1, 3 P2, 1 P3. Round 2 on `55ed06dfc0`: APPROVE, 3 P2
  folded into B. Code review round 1 on `642ed68ae6`: REQUEST_CHANGES, 2 P1 and 3 P2, all fixed (decision 6).
  Round 2 on `ab67051dc0`: APPROVE; its P2 (a delayed tap surviving a structure change that returns, A -> B -> A)
  fixed in `2e6e11a2ed`: the epoch is a generation that advances on every structure change, with a test.
- Reported by the coordinator (2026-12-15): Android at `642ed68ae6` compiles on lidge; two Robolectric failures on
  the photo and error paths, which the Android owner fixes on top of `ab67051dc0`.
- Observed on this Mac (Command Line Tools only, no Xcode or JDK):
  - `apps/mobile/modules/goat-bot-roster/tests/run-ios.sh`: the shipped Swift (model, path parser, image loader,
    avatar, controls, view) compiled for Mac Catalyst and run: 205/205 checks (layout at 320/390/430/744 pt and
    font scales 1.0/1.4/2.0, wrap and justify-around, height requests once per height and frame, accessibility
    elements, labels, ids, disabled state and reading order after a reorder, taps with epoch, reuse by id,
    refusal, photo limits, panorama bound and fallback, populated stamp).
  - `pnpm exec tsc --noEmit -p .` in apps/mobile: exit 0 (on `ab67051dc0`).
  - On `2e6e11a2ed`: `src/features/workspace` and `reactCompilerCoverage`: 39 files, 2,314 tests pass.
  - Full mobile suite on `642ed68ae6` (`vp test run --project unit --project react --maxWorkers=6`): 1,137 files,
    10,843 tests pass, 1 skipped (the suite's own). On the first targeted run `GoatBotRouteScreen.pool.test.tsx`
    loaded react-native-svg through the barrel; the lazy wrapper fixed it.
  - `pnpm check:ratchets`: pass (no new layer sites). `pnpm check:i18n`: 0 missing. oxlint on changed files: clean.
- NOT RUN: iOS simulator SDK compile and Release Hermes simulator build (no Xcode on this Mac); Android Gradle,
  Kotlin compile and Robolectric (`./gradlew :goat-bot-roster:testDebugUnitTest`, lidge); device parity screenshots
  and first-populated measurements (coordinator: paired devices).


## Integration verification

- After the initial Android compile, two test failures exposed a valid SVG fixture and a legacy bitmap shadow accepting invalid bytes. The corrected test requests native graphics and supplies an incomplete curve. A clean Gradle run at `dc752f5ab14` passed all nine Robolectric and five SVG tests without cached outputs.
- A new test proved a withdrawn roster could still count as populated. Both platforms now cancel the pending callback, and the unused Swift height history was removed. The simulator SDK compiled and the Catalyst harness passed 207 checks.
- Three further tests reproduced late actions after unmount, loss of access or a chat remap, and a placeholder counted as a real profile. Dispatch now checks the committed screen, current grant and opaque revision. The revision changes with owner, session, roster layout and generation. The label and status text stay outside the navigation identity. Five files including React Compiler coverage passed 2,112 checks, with mobile type checking and scoped lint clean.
- The Release Hermes simulator showed three live native entries and moved Atlas between the pinned section and the list. In one run at `dc752f5ab14` a frame with three live rows was recorded 16.1 ms after props and 4,238 ms after process start. A previous candidate measured 27.9 ms and 6,558 ms. These observations include different host loads. There is no matched comparison or physical-device timing claim.
- NOT RUN: physical phones, matched iOS and Android timings across screen sizes and font settings.

The delayed-action follow-up review caught a standalone-to-Pool change before React commits.
The new regression failed on `5b01b1f8056` with one unintended navigation. Checking the current
route for standalone actions as well as pooled actions removed it. All 57 targeted cases passed.
