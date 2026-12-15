# Native Bot Home roster on iOS and Android

## Goal

The live Bot Home list on the Bots tab (the pinned face grid and the member rows below it) draws with
native views: UIKit on iOS and Android views on Android. Rows, pin order, taps, pin and unpin, Show more,
the needs-you dot, status lines, avatars (photo, preset face, emoji or initial, drawn GOAT face) and
localized accessibility stay as they are today, and the first populated display is measured on a device
clock. React Native keeps the screen around the list (header, machine pill, connection strip, pairing card,
sheets) and owns every decision: the native view draws what it is given and reports taps.

Phase: P/A (plan and audit). No product edits until the coordinator grants phase B.

## Baseline & Audit Evidence

Baseline `b64506f7a36` (`origin/goat2`, includes #6074 and #6063), read on 2026-12-15. Inferred from reading
code unless marked observed.

- **Today's list.** `apps/mobile/src/features/workspace/BotsTabScreen.tsx` renders the grid and rows as React
  Native views inside one `ScrollView` (`:682-861`): `PinnedBotFace` (`:289-348`), `BotRow` (`:350-409`),
  `RosterFace` with the needs-you dot (`:261-286`), `MainBotFace` with its own face subscription (`:250-259`).
  Each row runs `useBotStatus` (`:201-232`): its conversation shell (`useBotRowShell`), owned asks and the
  minute clock give needs-you, working and the subtitle.
- **Pin order** (`:523-557`): main first, then saved pins per computer (`useMobileBotPinnedIds`) or the first
  three, capped at six; unpinned rows collapse to six behind Show more. Pin and unpin write through
  `setMobileBotPinnedIds` (`:541-553`).
- **Tap routing and checks** (`:505-521`): a member without a session while the roster has an error shows an
  alert; otherwise `selectDetail("GoatBot", { botId, rosterEnvironmentId? })`. New-bot permission checks
  (`:587-609`) belong to the header `+` and stay in React Native.
- **8/10 state.** The connection strip (`:780-821`) explains a Home that is waiting while 8 of 10 machines are
  online (tests `BotsTabScreen.test.tsx:540-600`). It stays a React Native view below the native list.
- **Avatars (#6063).** `MobileBotProfileAvatar` -> `GoatBotFaceAvatar` (`apps/mobile/src/features/goat-bot/GoatBotFace.tsx:289-405`)
  picks, in order: a resolved image (only `file://` or `data:image/`, `mobileBotAvatarPath.ts:4-13`; host paths
  resolve over Pen into the local media cache, `useMobileBotAvatarUri.ts:7-22`, `lib/environmentMediaUri.ts:74-146`),
  a preset shape (`MobileBotFacePreset.tsx:247-314`, eyes from the private `memberStateEyes`), an emoji or
  initial on the bot's colour (`goatBotPicture`, `goatBotSleepingAccent`), else the drawn GOAT head
  (`goatBotHeadArt`). A ring shows the state; a failed image falls back to the next kind. Roster faces are
  still (no eye motion); members are always `idle`, only the main face follows `useMobileGoatBotFace`.
- **Native precedent.** `apps/mobile/modules/goat-thread-feed` (#6066) is a separate Expo module with
  UIKit and RecyclerView views, a theme payload resolved in JS (`src/theme.ts`), a linked check at first render
  (`src/native/goatThreadFeedLinked.ts`) with a React Native fallback, and test harnesses that compile the
  shipped Swift for the simulator SDK and run it on Mac Catalyst (`tests/run-ios.sh`) and Robolectric tests for
  Kotlin. Modules under `apps/mobile/modules` link automatically (no `package.json` dependency).
- **Sizing.** expo-modules-core 58.0.22 lets a view set its own Yoga size: iOS `ExpoFabricView.setViewSize` /
  `setStyleSize`, Android `ExpoView.shadowNodeProxy.setStyleSize` (flushed in pre-draw).
- **GOAT 1.** v1 `916b5ccc1b2` drew the roster in React Native (`apps/mobile/src/features/goat-bot/MobileBotRosterView.tsx`)
  and had no native list module; its native views were controls (segmented control, sidebar tab bar, composer).
  Nothing to lift; the profile-face rule (#6063) already follows v1 `MobileBotRosterView.tsx:218,462`.
- **Freeze guard.** `apps/mobile/src/freezeGuard.test.ts` requires a reviewed entry for every native
  Function/AsyncFunction under `apps/mobile/modules`. The planned view has props and events only, so no entry.

## Plan (for review)

### Shape

One new Expo module, `apps/mobile/modules/goat-bot-roster` (view `GoatBotRosterView`), modelled on
goat-thread-feed. A separate module keeps the shared `GoatNativeControlsModule.swift`/Kotlin module files
untouched and gives the roster its own podspec, Gradle file and test harness.

The native view is a self-sizing, non-scrolling block that replaces the grid and the rows inside the existing
`ScrollView`. The roster is small (at most 6 pinned, 6 collapsed rows, all rows only after Show more), so a
plain view pool keyed by bot id with manual layout is enough; no recycler. The strip, pairing card, bottom
clearance and Muse dock stay where they are. The view computes its height for its width and font scale and
sets it with `setStyleSize(nil, height)`, so Yoga lays out the views below without a JS round trip. To avoid a
zero-height first frame, JS passes an estimated height from the same layout constants as `minHeight`; the
native height replaces it.

### Data flow (React Native decides, native draws)

1. `BotsTabScreen.tsx` keeps the roster, pin and tap logic. The pin/collapse computation (`:523-557`) moves
   into a pure `botsRosterLayout.ts` used by both paths, so order cannot drift.
2. `BotsTabScreen.nativeRoster.tsx` renders one headless probe per visible bot that runs the unchanged
   `useBotStatus`, `useMobileGoatBotFace` (main only) and `useMobileBotAvatarUri` (bots with a host photo
   only) and reports a row through a layout effect, so the first commit already carries every row.
3. A pure `botRosterModel.ts` turns each row into a payload: id, kind, section, name, subtitle, status
   (needs you / working / plain), localized accessibility labels (`gt`, same strings as today), pin
   affordance, and an avatar descriptor that follows `GoatBotFaceAvatarInner`'s order: image (only
   `file://` and `data:image/`, with the next kind as its failure fallback) -> preset (body, eyes, strokes,
   accent paths, fill) -> picture (text, size, colours, dimmed) -> GOAT head (paths). Colours come from the
   theme tokens through `useResolveClassNames` and `themeColorToNativeColor`, as goat-thread-feed does.
4. The view emits one `onRosterAction` event: `open`, `pin`, `unpin`, `toggleMore` with the bot id and the
   model revision. JS ignores an event whose revision or id is no longer current, then calls the existing
   `openBotEntry`, `pinMember`, `unpinMember` or `setShowAllBots`; `pinMember` also re-checks the cap.

The native side never sees environment ids, session ids, host paths, tokens or Pen state: only bot ids,
display text, local image URIs, colours and path data. It logs no names or URIs.

### Native drawing

- iOS: `GoatBotRosterView` (UIView, manual layout), tile and row subviews reused by id,
  `RosterAvatarView` with `CAShapeLayer`s and `UIImageView`, and a small SVG path-data parser
  (M L H V C S Q T A Z, absolute and relative) into `CGPath`. System font at weights 500/600 scaled with
  `UIFontMetrics`; `chevron.right` as the SF Symbol RN uses on iOS.
- Android: `GoatBotRosterView` (ViewGroup with `onMeasure`/`onLayout`), avatar drawn on `Canvas` with
  `androidx.core.graphics.PathParser`, chevron and pin from the same Tabler/SVG path data RN draws, sp text.
- Layout copies today's classes: grid `px-4 pt-3 mb-5`, wrap with per-line justify-around and 16 row gap,
  tile 31% width clamped 96-112 (single bot: up to 280 with its status), 66 face, 10 gap, 14/13 text, Unpin
  pill 36 high; rows 64 min height, 34 face, 16/13 text, meta chip with 8 dot, chevron 12, pin button 44x44,
  disabled at 0.4; Show more chip 44 high. Pressed states copy the RN opacities and `bg-row-hover`.
- Accessibility: every tile, row, pin, unpin and Show more is one button element with the JS label and
  disabled state; ids mirror today's test ids (`bots-pinned-grid`, `bots-show-more`,
  `bot-row-status-needs-you`, `bot-row-status-working`, `bots-needs-you-dot`) as accessibility
  identifiers on iOS and test tags on Android, so Phone Use and E2E find the same targets.

### Fallback (React Native list stays, only for these cases)

- The view is not linked in this binary (Expo Go, web, unit tests, an older binary): decided once at first
  render with `requireOptionalNativeModule` plus the view config, no flash.
- Preview demo mode (showcase data with `WorkspaceBotGlyph`, not the live roster).
- The view reports `onUnsupported` (a payload it cannot decode or a path it cannot parse): this mount
  switches to React Native and logs a warning with the reason; the event is also counted in the measurement.

### Measuring the first populated display

The view stamps, once per mount, the first frame that shows at least one populated row: iOS in the next
`CADisplayLink` tick after layout with rows, Android in `Choreographer.postFrameCallback` after the first draw
with rows. It reports `sinceProcessStartMs` (iOS process start from `sysctl`, Android
`Process.getStartUptimeMillis`) and `sinceMountMs` through `os_log` / `Log.i` (tag `GoatBotRoster`, counts
only) and the `onFirstPopulatedDisplay` event. The baseline uses the same clock: a measurement-only patch on
`b64506f7a36` (never committed) stamps the React Native grid's first populated layout. Runs: Release Hermes,
cold launch into Bots, isolated seeded GOAT Dev host (`scripts/mobile-paired-e2e.ts`) with 3 and 12 bots,
one photo, one preset, one emoji; 10 runs each, median and p90.

### Files (phase B)

- New: `apps/mobile/modules/goat-bot-roster/**` (config, podspec, Gradle, Swift, Kotlin, `src/contract.ts`,
  `src/GoatBotRosterView.tsx`, Swift and Kotlin tests, harness scripts).
- Changed: `apps/mobile/src/features/workspace/BotsTabScreen.tsx`; new `BotsTabScreen.nativeRoster.tsx`,
  `botsRosterLayout.ts`, `botRosterModel.ts` and tests beside them.
- Needs coordination (shared): export `memberStateEyes` (pure) from
  `apps/mobile/src/features/goat-bot/MobileBotFacePreset.tsx`, so preset eyes have one source. Without it, a
  preset main bot could only be drawn idle.

### Slices and proofs

1. B1 iOS: module, contract, model builder, Swift view; JS model tests; Swift harness (path parser incl.
   arcs, layout at 320/390/430 pt and font scales 1.0/1.4/2.0, accessibility tree, image failure fallback,
   one first-populated stamp, id-stable reuse).
2. B2 Android: Kotlin view; Robolectric tests for the same cases, built on lidge (`scripts/android-build.sh`).
3. B3 wiring: `BotsTabScreen` native path, probes, fallback, stale-event guard; mounted tests with a fake
   native view (taps, pins, cap, alert, refusal, photo edit, 8/10 strip, localized labels); existing
   `BotsTabScreen.test.tsx` stays green on the RN path; mobile typecheck, changed-file lint, React Compiler
   coverage, `pnpm check:ratchets`, `pnpm check:i18n`.
4. B4 device proof: iOS Release Hermes on GOAT Dev iPhone paired to the isolated host, light and dark,
   large text, screenshots of RN and native side by side; first-populated numbers before and after; Android
   emulator proof by the parent or on lidge if an emulator is available there. Local review (Codex
   gpt-6.1-terra xhigh) before READY.

## Decisions

1. Separate module `goat-bot-roster` over adding to goat-native-controls (lane, 2026-12-15): own build files
   and tests, no edits to the shared module files.
2. Non-scrolling self-sized native block inside the existing ScrollView (lane, 2026-12-15): keeps the strip,
   pairing card, bottom clearance and demo order; the roster is too small to need recycling.
3. React Native keeps all routing, pin writes and permission checks; the native view only reports taps
   (lane, 2026-12-15).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_native1215_roster` | native roster lane | plan only (phase P/A) | base `b64506f7a36` (2026-12-15) |

## Verification Proofs

Phase P/A reads only. NOT RUN: every build, test and device check above (phase B).

## Open Gaps

1. Phase B grant from the coordinator.
2. Coordination for the `memberStateEyes` export in `MobileBotFacePreset.tsx`.
3. Android emulator for the device proof: parent or lidge.
4. Independent plan review (Neon) result.
