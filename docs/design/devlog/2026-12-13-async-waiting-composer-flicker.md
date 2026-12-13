# 2026-12-13 Async Waiting Bottom Composer Flicker Fix

## Goal

Eliminate bottom composer flickering while a thread is waiting on an asynchronous background process (`● Waiting · <label> | Details | Stop`), with zero performance regression across web/desktop compositing, React render counts, bundle size, and host/client sync.

## Baseline & Root Cause Audit

- **Baseline commit:** `6deac2c68d7dbdcfa4efb0bd3cff904731d6bebc` (`origin/goat2`)
- **Work class:** C3 (`packages/goat2-client/src/{cardSync,snapshotCache,hostStore}.ts` shared state + `apps/web/src/components/chat/` composer banner surface, notice overflow measurement & indicator + `apps/web/src/motion/motion.css` + browser/unit regression tests).
- **Verified findings (Chromium + CDP `LayerTree` + React render counter + host audit + Dual A-Gate):**
  1. **Compositor `backdrop-filter` + `mask-image` + animated opacity dot overlap (primary visual flicker on macOS Electron/Metal):**
     - `apps/web/src/components/chat/ComposerBanner.tsx` (`Surface` and `Peek`) is the sole non-modal `backdrop-filter` surface left in the chat/composer/thread view (`before:backdrop-blur-(--glass-surface-blur) before:backdrop-saturate-(--glass-saturation)` -> computed `blur(24px) saturate(1.08)` in dark mode / `blur(18px) saturate(1.14)` in light mode), combined with `before:mask-t-from-transparent before:mask-t-from-4 before:mask-t-to-black before:mask-t-to-4` over a `calc(1rem + 1px)` (`17px`) overlap with the opaque `ComposerSurface.Main` (`z-10`).
     - `apps/web/src/components/chat/ThreadActivityBanners.tsx` (`backgroundWorkBannerItem`, lines 254–261) is the sole composer banner containing an infinite CSS animation: `motion-safe:animate-status-pulse` (`status-pulse 2s infinite`, `steps(6)` opacity `1 <-> 0.5`).
     - On an isolated async `Waiting` thread in dark mode (`1440×900`), CDP `LayerTree` measured 5 extra composited layers around the composer (`composer-area` 883×138, `ComposerBanner.Surface::before` 741×51, `ComposerSurface.Main` 805×115 & 785×105, and the 6×6 animated dot).
     - `motion-safe:animate-status-pulse` also ignored both `html[data-motion-rest="true"]` (20s idle freeze in `apps/web/src/motion/motion.css:101-111`, which only pauses `.visible-animate-status-pulse`) and `html[data-reduced-motion="true"]`. Because Tailwind compiles `motion-safe:animate-status-pulse` to `.motion-safe\:animate-status-pulse`, `motion.css` must target `[class*="animate-status-pulse"]` (not `.animate-status-pulse`).
     - Same macOS Metal compositor failure class documented in `docs/design/devlog/2026-12-09-pr-row-hover-tile-flicker.md` (and already removed from popups/dialogs/toasts in `popupPolish.browser.test.tsx`).
     - **A-Gate geometry catch (Request Dock & `ComposerStashMenu`):** Both `[data-goat2-dock]` (`useRequestDock.tsx:742-748`, `useDock.tsx:109`, `dock.css:3-5`) and `ComposerStashControls.tsx:131-132` render `<ComposerBanner.Root>` with `placement="attached"` *without* the `-mb-[calc(1rem+1px)]` tuck behind `ComposerSurface.Main`. Removing `before:mask-t-from-4` while leaving `before:inset-0` would leak an opaque 16px skirt. Replacing `before:inset-0` + mask on `attached` with `before:inset-x-0 before:top-0 before:bottom-4 before:border-b-0` and adjusting `--background-image-composer-seam-above` in `apps/web/src/index.css:266-273` to `max(0px, calc(var(--chat-composer-attachment-overlap) - 1rem))` preserves the exact 1px seam bleed with zero `mask-image`, zero `backdrop-filter`, and zero skirt leak.
  2. **Every-frame `ResizeObserver` flicker loop in `NoticeContent` / `NoticeText` (`apps/web/src/components/chat/ComposerBannerStack.tsx:262, 366`):**
     - `const recoveredWidth = detailsRef.current ? detailsRef.current.offsetWidth + 4 : 0;` hardcodes `+ 4` px while the parent flex container uses `gap-1` (`0.25rem`). At non-16px root font sizes (user setting 12–20px, e.g. 13px or 14px), `0.25rem` is `3.25px`–`3.5px`, so `offsetWidth + 4` over-reserves space. When a long single-line title like `Waiting · Watch ci:full 49099445368 (6deac2c68d7d) to completion` overflows within that margin, `showDetails` toggles `false <-> true` every frame via `ResizeObserver`.
     - Fix: measure `detailsRef.current.getBoundingClientRect().width + columnGap` (reading `getComputedStyle(parent).columnGap`), and subtract `1px` hide hysteresis when `detailsRef.current` is already mounted so fractional rounding cannot oscillate `showDetails`.
  3. **No-op same-`cardSeq` `card_changed` refreshes re-render the open thread & composer (render-churn perf fix):**
     - Live `card_changed` frames in `HostClientFrames.onFrame()` (`packages/goat2-client/src/hostClient/frames.ts:78-86`) bypass `hostStore.ts:apply()` and flow through `cardFrameStep()` -> `writeCard()` -> `stageCardWrite()` (`packages/goat2-client/src/snapshotCache.ts:175-197`), which only checked reference identity `prev === card`. `hostStore.ts:433` also only checked `prev === nextCard`.
     - Because every WebSocket frame is freshly parsed JSON, identical same-`cardSeq` `CardUpdate::Refreshed` frames (e.g. from `pr_sync`, `pr_watch`, `refresh_overlay_card`, `attention`) replaced `state.cards[key]`, bumped `cardsPublishVersion`, woke `cardWatchers`, and forced full React commits of `ThreadColumn`, `V1ThreadComposer`, `V1ThreadComposerBannerStack`, and `V1ThreadTimeline` (`LegendList2`).
     - Fix: add shared zero-allocation structural comparator `sameCardValue(prev, next)` in `packages/goat2-client/src/cardSync.ts`, strictly gated on `typeof prev.cardSeq === "number" && prev.cardSeq === next.cardSeq` (O(1) on normal `cardSeq`-advancing frames; safe for partial mock cards in tests). Apply in both `stageCardWrite()` (`snapshotCache.ts:183`) and `apply()` (`hostStore.ts:433`, preserving `clearEndedThreadTransient` on ended cards when reusing `prev`).
  4. **Host & Mobile audit:**
     - Rust host (`crates/goat2-host-terminal/src/bg_process.rs`, `bg_process_supervisor.rs`, `crates/goat2-host-core/src/core/card_overlay.rs`, `crates/goat2-host-ws/src/ws/{cards_feed,cards_client,fanout}.rs`): `bg_process` only notifies on start/stop/exit (never per stdout chunk), and every served card path passes through `with_fence` -> `active_background_processes`. Zero host changes needed (`crates/goat2-host-core/src/` net prod lines = `0`).
     - Mobile (`apps/mobile/src/features/threads/ComposerStatusBanners.tsx`): renders static `SymbolView` without `backdrop-filter` or `animate-status-pulse` and does not project `activeBackgroundProcesses` yet (left untouched).
  5. **GOAT 1 provenance (`916b5ccc1b2`):**
     - GOAT 1 had the same blur+mask on `ComposerBanner.Surface`, `motion-safe:animate-status-pulse` on `ThreadActivityBanners.tsx:257`, and `offsetWidth + 4` on `ComposerBannerStack.tsx:260`.
     - Deliberate GOAT 2 divergences: (a) GOAT 2's `ComposerSurface.Main` is opaque (`ComposerSurface.tsx:49`, `app.css:11,125`), so opaque trimmed `Surface::before` avoids redundant `backdrop-filter` + `mask-image` compositing; (b) calm static Waiting dot avoids infinite GPU repaints over the composer seam and aligns with `docs/MOTION.md:30`; (c) measured `columnGap` + `1px` hysteresis prevents `ResizeObserver` flicker at non-16px root font sizes.

## Planned Fix

1. **`apps/web/src/components/chat/ComposerBanner.tsx` & `apps/web/src/index.css`**:
   - On `Surface`, replace `before:inset-0` + `before:mask-t-from-*` on `placement === "attached"` with `before:inset-x-0 before:top-0 before:bottom-4 before:rounded-t-2xl before:border-b-0` (keeping `before:inset-0 before:rounded-2xl` on `floating`), make `Surface` and `Peek` opaque (`before:bg-(--chat-composer-attached-surface)` / `bg-(--chat-composer-attached-surface)`), drop `backdrop-blur-*`/`backdrop-saturate-*` and `supports-[...]`/`not-supports-[...]`, and use plain `dark:before:bg-composer-seam-above`.
   - Update `--background-image-composer-seam-above` in `apps/web/src/index.css:266-273` to offset from `max(0px, calc(var(--chat-composer-attachment-overlap) - 1rem))` (`1px` on attached, `0px` on floating).
   - Remove now-dead `[data-composer-banner-surface]::before` and `[data-slot="composer-banner-peek"]` backdrop-filter overrides from `apps/web/src/index.css:994-1008` and `apps/web/src/desktop/windowMaterial.css:14-16`.
2. **`apps/web/src/components/chat/ThreadActivityBanners.tsx` & `apps/web/src/motion/motion.css`**:
   - Remove `motion-safe:animate-status-pulse` from `backgroundWorkBannerItem`'s waiting dot.
   - Extend `apps/web/src/motion/motion.css` to pause `[class*="animate-status-pulse"]` under `html[data-motion-rest="true"]` and disable under `@media (prefers-reduced-motion: reduce)` / `html[data-reduced-motion="true"]`. This also pauses remaining `motion-safe:animate-status-pulse` indicators (sidebar status badges in `ThreadStatusIndicators.tsx` and `PreviewChromeRow.tsx`) during the 20s idle freeze, matching how spinners are already paused at rest.
3. **`packages/goat2-client/src/{cardSync,snapshotCache,hostStore}.ts`**:
   - Export `sameCardValue(prev, next)` from `cardSync.ts`, gated on `typeof prev.cardSeq === "number" && prev.cardSeq === next.cardSeq`.
   - Short-circuit identical same-`cardSeq` writes in `stageCardWrite()` (`snapshotCache.ts`) and reuse `prev` in `hostStore.ts:apply()` (preserving `clearEndedThreadTransient`).
4. **`apps/web/src/components/chat/ComposerBannerStack.tsx`**:
   - In `NoticeText` and `NoticeContent`, compute `recoveredWidth` from `detailsRef.current.getBoundingClientRect().width + columnGap` (traversing `display: contents` to the flex container's `getComputedStyle(container).columnGap`) with `1px` hide hysteresis when `detailsRef.current` is mounted.

## Gate Log

- **Dual A-Gate:** COMPLETED (incorporated all P0/P1/P2 findings from `antigravity/gemini-4-neon` (`thr_f9bfd6b28a84cc429f32b0ed6eef90bd`) and `codex/anthropic/claude-opus-5-5` (`thr_9fc2837fbcb737072843e3bfb58652ac`): `HostClient`/`stageCardWrite` live path, Request Dock / `ComposerStashMenu` trimmed `before:bottom-4` + seam shadow offset, `NoticeContent`/`NoticeText` measured `columnGap` + hysteresis loop fix, `[class*="animate-status-pulse"]` selector, `clearEndedThreadTransient` preservation, GOAT 1 provenance).
- **RED -> GREEN proof against baseline `6deac2c68d7dbdcfa4efb0bd3cff904731d6bebc`:**
  - **RED on baseline:**
    - `packages/goat2-client/src/hostStore.test.ts`: FAILED (`cleared.cards` replaced on identical same-`cardSeq` refresh).
    - `packages/goat2-client/src/hostClient/core.test.ts`: FAILED (`allWakes` called 3 times for 3 identical same-`cardSeq` refreshes).
    - `apps/web/src/motion/motionCss.test.ts`: FAILED (missing `html[data-motion-rest="true"] [class*="animate-status-pulse"]`).
    - `apps/web/src/composer/AsyncWaitingComposerStability.browser.test.tsx`: ALL tests FAILED (`beforeStyle.backdropFilter` was `"blur(18px) saturate(1.14)"`, `NoticeContent` oscillated `12` DOM mutations across `12` frames with `ResizeObserver loop completed with undelivered notifications` at `13px`/`14px`/`15px` root font sizes, and `motion-safe:animate-status-pulse` stayed `"running"` under `data-motion-rest="true"`).
  - **GREEN after fix:**
    - `pnpm --filter @goat2/client test`: 257/257 files (2,419/2,419 tests) PASS.
    - `pnpm --filter @goat2/web exec vitest run --project unit src/composer/threadComposerBanners.test.ts src/composer/ThreadComposerBannerStack.test.tsx src/composer/V1ThreadComposer.test.tsx src/motion/motionCss.test.ts src/threads/threadStateParity.test.tsx src/threads/QueuedMessages.test.tsx`: 6/6 files (52/52 tests) PASS.
    - `pnpm --filter @goat2/web exec vitest run --project browser src/composer/AsyncWaitingComposerStability.browser.test.tsx src/composer/ComposerStatusBanners.browser.test.tsx src/perf/timelineStreamingRenders.browser.test.tsx src/perf/threadsScreenRenders.browser.test.tsx src/perf/threadsScreenSurfaces.browser.test.tsx src/timeline/ScrollToEndPosition.browser.test.tsx`: 6/6 files (35/35 tests) PASS.
    - `pnpm --filter @goat2/web exec vitest run --project browser-perf --no-file-parallelism src/perf/ownerLoad.performance.browser.test.tsx`: 14/14 tests PASS.
    - `pnpm -r typecheck`: PASS (all 22 workspace packages).
    - `pnpm lint:oxlint` on all 11 changed TS/TSX files: 0 warnings, 0 errors.
    - `pnpm check:ratchets`: PASS (0 failures, React Compiler bailouts = 0).
    - `pnpm check:i18n`: PASS (9 languages, 10,577 keys, 0 problems).
    - `pnpm check:frontend`: PASS (0 new layer violations).
    - `node apps/web/scripts/check-entry-bundle.mjs`: PASS (`entry JS`: `1,417,220 B` gzip; `first-frame JS, threads with a terminal drawer`: `2,911,291 B < 2,960,000 B` gzip).
    - `crates/goat2-host-core/src/` net prod lines: `0` (`<= 0`).
- **Dual C-Gate:** APPROVED (`antigravity/gemini-4-neon` `thr_f2f5e75510474c49af610238db0d6603`: `APPROVE`, 0 P0/P1; `codex/anthropic/claude-opus-5-5` `thr_6cf1566c01cb437fbb6b70e56451a215`: `APPROVE`, 0 P0/P1; P2/P3 test-assertion strengthening folded in and re-verified).
- **NOT RUN:**
  - Live macOS Electron/Metal desktop visual capture of the pre-fix flicker (verified compositing removal, animation-free state, and Light/Dark Chromium screenshots via `AsyncWaitingComposerStability.browser.test.tsx`).
  - `apps/mobile` iOS Simulator / Android emulator run (`apps/mobile` is untouched; audited clean).
  - Rust workspace tests/clippy (0 Rust files modified).
