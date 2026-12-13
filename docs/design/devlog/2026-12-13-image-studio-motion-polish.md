# Image Studio (Media Studio) Motion & `$dev-design` Polish (Web + Mobile)

## Goal

Elevate **Image Studio (Media Studio)** across both **Web/Desktop** (`apps/web/src/media-gen/**`, `apps/web/src/slot-features/media-studio/**`) and **Mobile** (`apps/mobile/src/features/media-gen/**`) to studio-grade polish:

- Compositor-only (`transform`, `opacity`) motion and `0fr <-> 1fr` disclosure choreography reusing `apps/web/src/motion/` (`motion.css`, `microMotion.css`, `MediaRevealFrame`, `DisclosureFold`) on Web and UI-thread Reanimated (`withTiming`, `withSpring`, `FadeIn`/`FadeOut`, `useReducedMotion()`, `ReduceMotion.System`) on Mobile.
- Zero jarring pop-in: generation-in-progress shimmer cards settle smoothly into decoded artwork; Lightbox / Viewer and Inspector open, close, navigate, and zoom smoothly.
- Zero raw technical text: no raw provider slugs (`codex_cli`, `antigravity_cli`, `grok_cli`, `xai`), raw model slugs, raw secret env names (`OPENAI_API_KEY`), hardcoded unlocalized brush sizes, or raw JSON/HTTP error dumps.
- Complete `UX-STATE-01` states (masonry loading skeletons, explained empty states with next actions, recoverable error states) and `DESIGN.md` compliance (`>= 12px` typography floor, pure monochrome chrome, zero `backdrop-filter` animation spikes, zero side-accent bars, full reduced-motion and 20s idle-freeze compliance).

## Classification

**C2 (Cross-platform UI polish slice)** — bounded strictly to owned Web + Mobile Image Studio surfaces and their i18n keys (0 Rust lines, 0 shared contract/schema changes).

## Baseline & Audit Evidence

Baseline commit: `12d3a8cefa07ff231c6d759b831ad49cfe6e3b3f` on branch `goat/097afdb8` (2026-12-13).
All findings below were **observed by reading source files** on `12d3a8cefa07ff231c6d759b831ad49cfe6e3b3f`:

### Web Audit (`apps/web/src/media-gen/`, `apps/web/src/slot-features/media-studio/`)

1. **Typography floor violations (`DESIGN.md` §8.1 `FE-TYPO-FLOOR-01`, floor `>= 12px`):**
   - `apps/web/src/media-gen/media-studio.css:184` (`.ms-tile-badge`), `:472` (`.ms-kbd`), `:590` (`.ms-side-label`), `:685` (`.ms-ratio`), `:1121` (`.ms-group-label`), `:1129` (`.ms-chip-meta`), `:1217` (`.ms-prov-status`) use `font-size: 11px`.
   - `apps/web/src/media-gen/MediaGenCard.tsx:153,203` use `text-[11px]`.
2. **GPU & motion gaps:**
   - `apps/web/src/media-gen/media-studio.css:147,179` apply `backdrop-filter: blur(10px)` inside `.ms-tile-veil` (hover-fading overlay), risking GPU compositing spikes on tile hover.
   - `apps/web/src/media-gen/media-studio.css:206-221` uses a bespoke infinite `.ms-tile-pending::after` shimmer that ignores `observeVisibleAnimation`, `html[data-motion-rest="true"]` (20s idle freeze), and `html[data-reduced-motion="true"]`.
   - `apps/web/src/slot-features/media-studio/MediaGallery.tsx:142-227` has no staggered gallery entrance, no smooth decode reveal (`MediaRevealFrame`), and abrupt pop-in for newly generated artwork.
   - `apps/web/src/media-gen/MediaLightbox.tsx:63-116` snaps open/closed without backdrop or scale-fade choreography and hard-cuts between prev/next items.
   - `apps/web/src/media-gen/MediaGenCard.tsx:120-137,182-205` has a static running box (no `MediaRevealFrame` shimmer/settle) and abrupt save-path toggle (no `DisclosureFold`).
   - `apps/web/src/slot-features/media-studio/MediaPromptBar.tsx:122`, `MediaMaskPainter.tsx:78`, and `MediaProvidersPanel.tsx:149` lack compositor entrance/disclosure motion and tactile active feedback.
3. **Raw text & localization gaps:**
   - `apps/web/src/media-gen/MediaInspector.tsx:129` renders `formatMediaProviderLabel(item.provider, item.model)` (`xai · grok-imagine-video-1.5`, `codex_cli · codex-cli-image`).
   - `apps/web/src/media-gen/MediaGenCard.tsx:57` renders raw `data.model` slug directly.
   - `apps/web/src/slot-features/media-studio/MediaProvidersPanel.tsx:86,118` renders raw `p.routeDetail` (`codex CLI`, `agy CLI`) and raw `p.secretName` (`OPENAI_API_KEY`) as placeholder.
   - `apps/web/src/slot-features/media-studio/MediaMaskPainter.tsx:115` hardcodes English `"S"`, `"M"`, `"L"` brush labels and lacks `Escape` / `Cmd+Z` keyboard ergonomics.
   - `apps/web/src/slot-features/media-studio/MediaProvidersPanel.tsx:34,48,59`, `MediaGallery.tsx:281`, `MediaGenCard.tsx:89,127` pass raw error messages through without sanitizing JSON/HTTP/code dumps.
4. **`UX-STATE-01` gaps:**
   - `apps/web/src/slot-features/media-studio/MediaStudioMode.tsx:229` renders a blank div during loading instead of a masonry skeleton (`[data-goat-skeleton-delay]`).
   - `apps/web/src/media-gen/MediaPanelSurface.tsx:42` renders a blank div during loading instead of a preview + inspector skeleton.
   - `apps/web/src/slot-features/media-studio/MediaGallery.tsx:287-307` gives filtered empty states no explanation and no "Show all" recovery action.

### Mobile Audit (`apps/mobile/src/features/media-gen/`)

1. **Legacy JS-thread animation & missing Reanimated polish:**
   - `apps/mobile/src/features/media-gen/MobileMediaStudioScreen.tsx:36-43` uses legacy `react-native` `Animated.Value` pulsing without `useReducedMotion()`.
   - `apps/mobile/src/features/media-gen/MobileMediaTile.tsx:14-19` snaps images in with no skeleton-to-image crossfade and no tactile press spring.
   - `apps/mobile/src/features/media-gen/MobileMediaGenCard.tsx:123-157` uses a bare `ActivityIndicator` with no shimmer skeleton or smooth settle crossfade.
   - `apps/mobile/src/features/media-gen/MobileMediaViewer.tsx:101-109,217-225` snaps double-tap zoom (`scale.value = 2` with no spring), lacks pull-to-dismiss with backdrop fade, and lacks animated info panel disclosure.
2. **Raw text & missing selection state:**
   - `apps/mobile/src/features/media-gen/MobileMediaGenCard.tsx:65` renders raw `formatMediaProviderLabel(data.provider, data.model)` (`xai · grok-imagine-video-1.5`).
   - `apps/mobile/src/features/media-gen/MobileMediaViewer.tsx:315` renders raw `current.model` slug.
   - `apps/mobile/src/features/media-gen/MobileMediaProvidersSheet.tsx:96` renders raw `p.secretName` (`OPENAI_API_KEY`) as placeholder and raw `err.message` on errors.
   - `apps/mobile/src/features/media-gen/MobileMediaPromptCapsule.tsx:67` shows bare digit count (`"1"`) instead of `"×1"` and uses `text-sm` (`14px`) on `TextInput` instead of `text-base` (`16px`).
   - `apps/mobile/src/features/media-gen/MobileMediaOptionsSheet.tsx:108-113` does not highlight the currently selected `mode`, `ratio`, `resolution`, `duration`, or `count` choice, nor show human orientation descriptions alongside ratios.
3. **`UX-STATE-01` gaps:**
   - `apps/mobile/src/features/media-gen/MobileMediaStudioScreen.tsx:24,71-73` has a bare no-host text, static 2-box loading state, unstyled error row, and filtered empty state lacking a "Show all" action.

## Planned Architecture & Decisions

1. **Web motion reuse (`apps/web/src/motion/`):**
   - Reuse `MediaRevealFrame` (`phase="loading" | "ready"`) for `PendingTile`, `MediaTile` decode crossfade, and `MediaGenCard` running-to-completed settle, automatically gaining `observeVisibleAnimation`, `html[data-motion-rest="true"]` 20s idle freeze, and both `@media (prefers-reduced-motion: reduce)` and `html[data-reduced-motion="true"]`.
   - Reuse `DisclosureFold` for `MediaGenCard` save-to-path inline form.
   - Reuse `microMotion.css` (`[data-goat-view-enter]`, `[data-goat-skeleton-delay]`) for loading skeletons, alerts, and panel entrances.
   - Remove `backdrop-filter: blur(10px)` from hover-fading tile chips/badges; replace with crisp dark scrims + `1px` hairline rims to eliminate hover compositing spikes.
   - Lightbox close choreography: manage closing phase (`130ms` compositor scale-fade + backdrop fade, `0ms` under reduced motion) while immediately clearing `data-media-lightbox`, setting `inert` + `aria-hidden="true"` + `pointer-events: none` so focus, interaction, and existing synchronous close assertions remain rock-solid.
   - Staggered gallery tile entrance capped at 8 items (`28ms` step, max `224ms`) using compositor-only `transform`/`opacity`.
2. **Mobile UI-thread Reanimated polish:**
   - Add `apps/mobile/src/features/media-gen/motion.ts` with shared timing/spring tokens aligned with `@goat2/motion` (`240ms` media crossfade, `180ms` disclosure, `90ms` fast, crisp damping-24 spring).
   - Replace `Animated.Value` in `MobileMediaStudioScreen` with Reanimated shared value gated by `useReducedMotion()`.
   - Add skeleton-to-image crossfade and tactile press spring in `MobileMediaTile` and `MobileMediaGenCard`.
   - Add spring double-tap zoom, pull-to-dismiss with continuous backdrop fade, animated entry, and `FadeIn`/`FadeOut` info disclosure in `MobileMediaViewer`.
   - Keep every mobile file 100% clean on `reactCompilerCoverage`, `colorClassCoverage` (zero raw hex/rgba literals, zero gradients, zero `border-[lr]-`, `>= 12px` floor, zero em-dashes in UI literals), and `startupModuleGraph`.
3. **Zero raw text (`displayFormat.ts` on Web & Mobile):**
   - Add `apps/web/src/media-gen/displayFormat.ts` and `apps/mobile/src/features/media-gen/displayFormat.ts`:
     - Map known provider IDs (`openai`, `google`, `xai`, `codex_cli`, `antigravity_cli`, `grok_cli`) and known model slugs (`gpt-image-*`, `gemini-nano-banana-*`, `codex-cli-*`, `antigravity-cli-*`, `grok-cli-*`, `grok-imagine-*`, `veo-*`, `imagen-*`, `sora-*`) plus loaded capability `displayName` lookup into human-readable names while preserving unknown custom test fixtures cleanly.
     - Map aspect ratio tokens (`1:1`, `16:9`, `9:16`, `4:3`, `3:4`, `3:2`, `2:3`, `4:5`, `5:4`, `21:9`) to localized orientation descriptors for options sheets, inspectors, and accessibility labels.
     - Sanitize raw technical error strings (JSON/HTTP/snake_case error codes) into clean localized human recovery messages.
   - Add all new Web keys across all 9 `apps/web/src/i18n/translations/*/mediaGen.json` locales and all new Mobile `gt(...)` hashes across all 9 `apps/mobile/src/i18n/translations/*.json` locales.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/097afdb8` | Polish-L3 | Web + Mobile Image Studio motion & `$dev-design` polish | `12d3a8cefa07ff231c6d759b831ad49cfe6e3b3f` (baseline, 2026-12-13) |

## Dual A-Gate Reviews (Resolved Before Phase B)

Both independent reviewers completed their plan audits on baseline `12d3a8cefa07ff231c6d759b831ad49cfe6e3b3f`:
- **Reviewer 1 (`codex / anthropic/claude-opus-5-5`):** `CHANGES_REQUESTED` — 7 P1 + P2/P3 items.
- **Reviewer 2 (`antigravity / gemini-4-neon`):** `CHANGES_REQUESTED` — 2 P0 ratchet blockers + 7 P1 + P2/P3 items.

### Adopted P0/P1/P2 Resolutions

1. **Ratchet `feature-imports-core-internal` (P0):** Never import `apps/web/src/motion/*` or new `media-gen/*` files directly from `slot-features/media-studio/*`. Re-export `displayFormat` helpers through whitelisted `apps/web/src/media-gen/studio.ts`; import `motion.css` + `microMotion.css` and re-export `MediaRevealFrame` through whitelisted `apps/web/src/media-gen/HintButton.tsx`.
2. **Frozen `react-effect-hooks` / `manual-memo-hooks` ratchets (P0):** Zero new `useEffect`/`useLayoutEffect`/`useMemo`/`useCallback` hooks on Web. Use React 19 ref-callback cleanup in `MediaMaskPainter` for `Escape`/`Cmd+Z` and focus, ref callback + derived `loadedSrc === src` in `MediaTile`/`MediaGenCard`, and fold `MediaLightbox` close timer + focus return into its single existing `useEffect`.
3. **`MediaRevealFrame` layout & decode readiness (P1):** Add `.ms-reveal-fill` full-bleed overrides + `[data-goat-media-frame="loading"] > [data-goat-media-layer] { opacity: 0 }` in `media-studio.css`; pass explicit `aspectRatio` style; keep `.ms-tile-veil`/badges/actions outside the frame; settle images on `load`/`error`/`node.complete && node.naturalWidth > 0` and videos on `loadedmetadata`/`loadeddata`/`error`/`node.readyState >= 1`; wrap `PendingTile` background frame in `aria-hidden="true"` to avoid nested `role="status"`; do not double-wrap `MediaGenCard`'s `mediaSlot`.
4. **Masonry reflow replay guard (P1):** Track already-seen tile IDs and decoded URLs so column rebalancing (resize, pending job insert, opening Providers panel) never replays stagger animations or resets settled tiles to `loading`. On Mobile, rely on per-tile skeleton-to-image crossfade and press springs rather than `LegendList` recycled `entering` animations.
5. **`MediaLightbox` close phase, keyboard & focus (P1):** Accept `activeId: string | null` from parents (`MediaStudioMode`, `MediaPanelSurface`) so the lightbox owns its `130ms` compositor exit (instant under reduced motion) while immediately clearing `data-media-lightbox`, setting `inert` + `aria-hidden="true"` + `pointer-events: none`, detaching `keydown`, and returning focus to the tile trigger.
6. **Mobile `MobileMediaViewer` zoom/dismiss/backdrop (P1):** Compute `nextScale` before calling `withSpring` and `runOnJS(reportZoom)(nextScale > 1)` in double-tap; configure pull-to-dismiss `Gesture.Pan()` with `.enabled(!zoomed).activeOffsetY([-12, 12]).failOffsetX([-12, 12])` across both image and video pages; lift `dismissY` shared value to drive a sibling `<Animated.View className="absolute inset-0 bg-black">` backdrop fade while keeping the inset `<View>` intact; use `Modal transparent animationType="none"` with Reanimated open/close choreography (zero double-fade).
7. **Mobile constraints, i18n & ergonomics (P1/P2):** Keep local timing/spring tokens in `apps/mobile/src/features/media-gen/motion.ts` (zero `@goat2/motion` import); keep `accessibilityLabel={choice.value}` on ratio options with localized orientation in `accessibilityHint` + visible subtitle; use static `gt("...")` literals hashed via `hashSource` into all 9 mobile catalogs (using `프로바이더` in `ko.json`); call `cancelAnimation()` when idle/unmounted/reduced-motion; add `44pt` touch targets / `hitSlop`, `accessibilityRole="button"`, `accessibilityState={{ selected }}`, neutral monochrome failed card text, `text-base` (`16px`) on mobile `TextInput`, and `Retry` button in `MediaPanelSurface`.
8. **CI labels & Mobile Simulator Proof (P1 clarification):** Per the explicit coordinator Lane Packet (`authority.merge = false`), this PR opens Ready with `0 ci:*` labels and does not merge; the coordinator runs Release Hermes iOS Simulator proof via `thr_9e715430` before serial squash-merge. Recorded explicitly as `NOT RUN:` in Verification Proofs.

## Dual C-Gate Reviews (Resolved)

Both independent reviewers reviewed checkpoint `116cc68b2d1b93463ce4492ac45a910e096ab693`:
- **Reviewer 1 (`codex / anthropic/claude-opus-5-5`):** `CHANGES_REQUESTED` — 1 P1 + 3 P2 + P3 polish items.
- **Reviewer 2 (`codex / gpt-6.1-terra` xhigh — substituted after `antigravity / gemini-4-neon` hit individual quota):** `APPROVE` (0 P0/P1) + 4 P2 polish items.

### Adopted C-Gate Fixes

1. **[P1] `MediaGenCard` square/portrait height box:** Changed `.ms-reveal-inline` to `width: auto; max-width: 100%; max-height: 24rem; margin-inline: auto;` and capped running placeholder to `max-h-[24rem]` so square/portrait chat images never leave empty space below `24rem`.
2. **[P2] `MediaMaskPainter` ref stability:** Wrapped the mount focus + `keydown` ref callback in `useStableCallback` so brush/stroke re-renders never detach/refocus the dialog.
3. **[P2] `MobileMediaViewer` pinch & cancel safety:** Added `.maxPointers(1)` and `.onFinalize()` reset on `dismissPan`, plus duplicate-close guard (`closingRef`) and `finished !== false` check in `requestClose()`.
4. **[P2] `MobileMediaGenCard` reduced motion:** Query `AccessibilityInfo.isReduceMotionEnabled()` + subscribe to `reduceMotionChanged` so running placeholders stay static under reduced motion (never jumping on interval ticks).
5. **[P2] `MediaLightbox` reduced-motion focus return:** Track `lastOpenedIdRef` so reduced-motion close after arrow navigation returns focus to the currently navigated tile.
6. **[P2] `MediaGallery` reflow & error caching:** Removed `|| isNew` from `shouldEnter`, settled missing-URL tiles immediately, and kept `onError` out of `decodedMediaSrcs`.
7. **[P2/P3] `displayFormat.ts`, `MobileMediaStudioScreen.tsx`, `MediaStudioMode.tsx`:** Word-bounded `/\b429\b/`, caught leaked env secret names (`OPENAI_API_KEY`, etc.), used `.set()` consistently in `StudioShimmerOverlay`, routed no-host "Open settings" to `SETTINGS_MACHINES_PATH`, and added unit tests for reduced-motion Lightbox focus return, `MediaMaskPainter` `Escape`, and `MobileMediaViewer` cancelled pull-to-dismiss + duplicate-close guard.

## Dual C-Gate Round 1 (on `116cc68b2d1b93463ce4492ac45a910e096ab693`)

- **Reviewer 1 (`codex / anthropic/claude-opus-5-5`, `thr_045dff930fcfa32558838f8fb45485b2`):** `CHANGES_REQUESTED` — 1 P1 (`MediaGenCard` `.ms-reveal-inline` tall empty space under square/portrait images due to `width: 100%` + `aspect-ratio` while `<img>` was capped at `max-h-[24rem]`), plus P2/P3 improvements.
- **Reviewer 2 (`antigravity / gemini-4-neon` -> quota hit before 23:40 KST reset; substituted temporarily by `codex / gpt-6.1-terra` xhigh, `thr_6ff54b891765d517a514e4f4651dc5c6`):** `APPROVE` (0 P0/P1, 4 P2 items).

### Resolutions Applied
1. **P1 (`MediaGenCard` inline frame sizing):** Capped `.ms-reveal-inline` to `max-height: 24rem; width: auto; max-width: 100%; margin-inline: auto;` and constrained the inline `<img>` to `max-h-[24rem] w-full h-full object-contain` so square and portrait chat images never leave empty vertical padding.
2. **P2 (`MediaMaskPainter` ref callback stability):** Wrapped the dialog mount/keydown/focus-restore ref callback in `useStableCallback` so brush/stroke/undo re-renders do not detach and re-run focus restoration.
3. **P2 (`MobileMediaViewer` gesture isolation & cleanup):** Added `.maxPointers(1)` to `dismissPan` so 2-finger pinch cannot trigger dismiss, moved dismiss spring reset into `.onFinalize()` so cancelled gestures never strand `dismissY`/backdrop state, and guarded `onClose` with `closingRef` + `finished` check to prevent duplicate close callbacks.
4. **P2 (`MobileMediaGenCard` shimmer reduced motion):** Replaced the unguarded `setInterval` toggle with `AccessibilityInfo.isReduceMotionEnabled()` + `reduceMotionChanged` awareness so reduced-motion users see a calm static surface instead of a hard opacity flip.
5. **P2 (`MediaGallery` null/error handling & replay guard):** Stopped marking `onError` media as decoded/cached (falls back cleanly without hiding errors), settled missing-URL items out of infinite loading, and tightened the replay guard so `lastCreatedId` does not replay entrance on every column reflow.
6. **P2 (`MediaLightbox` reduced-motion focus restore):** Preserved `lastOpenedIdRef` across reduced-motion close so focus returns to the last viewed tile even after arrow-key navigation.
7. **P2 (`displayFormat` strict sanitization):** Tightened `429` matching with word boundaries and replaced verbose/technical unknown error payloads (env vars, provider errors, stack-like strings) with friendly localized fallbacks in both Web and Mobile.
8. **P3 (`MobileMediaStudioScreen` `.set()` consistency & `MediaStudioMode` no-host settings target):** Switched `MobileMediaStudioScreen` shared-value writes to `.set()` and pointed the no-host action to `"/settings/machines"` (staying within the `feature-imports-core-internal` ratchet).

## Verification Proofs (Post-C-Gate Round 1)

Observed fresh on the working tree after all Round 1 resolutions:
- `pnpm --filter @goat2/web exec vitest run src/media-gen/MediaStudio.test.tsx src/slot-features/media-studio/MediaStudioMode.test.tsx src/media-gen/api.test.ts` -> **PASS** (`3 passed (3)`, `13 passed (13)`).
- `pnpm --filter @goat2/web exec vitest run --project browser src/MediaStudio.browser.test.tsx` -> **PASS** (`1 passed (1)`, `2 passed (2)`); fresh Light & Dark screenshots of gallery + generating shimmer + prompt bar + providers panel + settled Lightbox/Inspector captured and visually inspected.
- `pnpm --filter @goat/mobile test` -> **PASS** (`1081 passed (1081)`, `10040 passed | 1 skipped (10041)`), including `reactCompilerCoverage.test.ts`, `colorClassCoverage.test.ts`, `startupModuleGraph.test.ts`, `catalogs.test.ts`, `ThreadFeed.*.test.tsx`, and all `features/media-gen/*` tests.
- `pnpm -r typecheck` -> **PASS** (all workspace packages and apps exited 0).
- `pnpm check:i18n` -> **PASS** (`9 languages`, `10869 keys`, `0 missing keys`, `0 problems`, `0 hard-coded UI text`).
- `pnpm lint:oxlint` -> **PASS** (`0 warnings`, `0 errors` on `12308 files`).
- `pnpm check:ratchets` -> **PASS** (`0` regressions; `feature-imports-core-internal: 0 / 0`, `react-effect-hooks: 139 / 139`, `react-effect-hooks-justified: 395 / 395`, `manual-memo-hooks: 25 / 25`).
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs` -> **PASS** (`entry JS: 1,422,339 B gzip`, max first-frame `2,934,056 B gzip < 2,960,000 B`, `goat.media-studio: 18,414 / 18,500 B gzip`).
- `NOT RUN:` Release Hermes iOS Simulator boot/screenshot (explicitly delegated to coordinator `thr_9e715430` per Polish-L3 Lane Packet before serial squash-merge).
- `NOT RUN:` Rust cargo tests (0 lines changed under `crates/`).

## Open Gaps

1. Commit Round 1 fixes and run `node scripts/check-discipline.ts origin/goat2 HEAD`.
2. Run Dual C-Gate Round 2 (`codex / anthropic/claude-opus-5-5` verifying Round 1 fixes + `antigravity / gemini-4-neon` full review post-quota-reset).
3. Push `goat/097afdb8`, open Ready PR against `goat2` with 0 `ci:*` labels (`authority.merge = false`), upload Light & Dark browser screenshots via `scripts/pr-evidence-upload.sh`, watch Fast CI to 100% green on exact HEAD, and report handoff via `origin.report`.
