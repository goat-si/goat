# 2026-12-11 — Zero-GPU-Spike Motion Core & Diff Review Batch Bar

- **Baseline:** `origin/goat2` @ `613edc4b4b0`
- **Scope:** Platform-neutral motion core under `@goat2/client/motion`, compositor-only Web motion renderer with 20s idle freeze and full reduced-motion coverage, Mobile Reanimated parity, and a pure-Web multi-file Diff Review Batch Bar in `V1ChangesSurface`.
- **Boundaries:** Zero edits under `crates/`, `apps/web/src/v1/seam/goat2/composer/`, `assetUrl.ts`, `ThreadMarkdownImage.tsx`, sidebar hover cards, `packages/v1/`, `scripts/ratchets.json`, or `pnpm-lock.yaml`.

## Decisions & Architecture

1. **Pure Shared Core (`packages/goat2-client/src/motion/` -> `@goat2/client/motion`)**:
   - Placed in `@goat2/client` rather than adding a new workspace package so both `@goat2/web` and `@goat/mobile` share one zero-dependency source of truth with zero `pnpm-lock.yaml` churn, enforced by `goat2-client-impure-imports == 0` and tested in CI Fast TypeScript checks.
   - Modules: `tokens.ts` (`MOTION_TOKENS`), `idleGovernor.ts` (clock-injected 20s idle freeze FSM: `active | resting | paused`), `shimmerArbiter.ts` (max-1 active shimmer per screen), `textReveal.ts` (CJK/Latin/surrogate-pair offset word reveal with selection hold and slow-frame degradation), and `mediaReveal.ts` (safe aspect-ratio parser + compositor reveal state).
2. **Web Motion Renderer (`apps/web/src/motion/`) & `v1-lift` Bridges**:
   - `motion.css`: strictly compositor-only (`transform`, `opacity`) keyframes, `grid-template-rows: 0fr <-> 1fr` disclosure choreography, zero standing `will-change`, zero block-level opacity replay (`RENDER-STABILITY-01`), `html[data-motion-rest="true"]` 20s idle freeze pausing all ambient infinite animations, and dual reduced-motion gating (`@media (prefers-reduced-motion: reduce)` + `html[data-reduced-motion="true"]`).
   - `motionClock.ts`: document-level controller bootstrapped once in `apps/web/src/main.tsx`, syncing `data-motion-rest`, OS + in-app reduced motion, visibility, passive user activity wakeups, and single-rAF phase alignment for infinite CSS animations.
   - `scripts/v1-lift.d/motion.txt`: bridges `apps/web/src/lib/visibleAnimation.ts` (adding `data-reduced-motion` and `data-motion-rest` observation via `MutationObserver`) and `apps/web/src/components/AnimatedHeight.tsx` (preserving `WizardPanel` `holdHeight` pixel lock without the double-rAF `scrollHeight` read storm).
   - `TimelineWorkEntryRow.tsx`: wraps expandable detail bodies in lazy `DisclosureFold` (`resetKey={workEntry.id}`, `instant={groupView !== null}` inside virtualized `LegendList` to prevent per-frame `onItemSizeChanged` thrashing, keeping `ScreenCellThumbnails` outside).
   - `TimelineWorkGroupRows.tsx` & `V1ThreadTimeline.tsx`: mounts `WebWorkShimmerArbiterProvider` and gates both `ActivityShimmerOverlay` and `.live-tool-shine` by rank (`Working` 3 > `Thinking` 2 > `LiveWorkEntry` 1 > `WorkGroupHeader` 0), plus `StreamingWordReveal` on plain-text non-shimmered live labels.
   - `ChatMarkdownMedia.tsx`: replaces ungated `animate-pulse` loading placeholder with inline-safe `<span>` `MediaRevealFrame` gated through `@v1/ui-helpers` (`observeVisibleAnimation`).
3. **Diff Review Batch Bar (`apps/web/src/v1/seam/goat2/changes/ReviewCommentBatchBar.tsx`)**:
   - Mounted in `V1ChangesSurface.tsx` inside `DisclosureFold` (neutral monochrome controls, zero side-accent bars, remote `machine` ref forwarded to `client.sendMessage`, `fenced` guard, 2-step inline Clear confirmation, 9-locale `changes.json` coverage).
4. **Mobile Parity (`apps/mobile/src/features/threads/`)**:
   - `work-shimmer-arbiter.ts` and `work-shimmer-steps.ts` delegate to `@goat2/client/motion`.
   - `thread-work-log.tsx` applies `.reduceMotion(ReduceMotion.System)` across disclosure layout, enter, exit, and fresh-row transitions, with all 7 unit test Reanimated mocks updated.

## Audits

- **A-Gate (independent pre-build audit):** Round 1 flagged 4 P0 and 4 P1 issues (`AnimatedHeight` `holdHeight` preservation, `LegendList` virtualization + lazy `DisclosureFold`, `LiveActivityRow` shimmer/shine inversion & provider mount, 7 mobile Reanimated mocks, ratchet/HTML/remote-machine guards); all resolved and cleared `A-GATE: PASS` in Round 2.
- **C-Gate (independent post-build diff audit):** `C-GATE: PASS` (0 P0, 0 P1, 6 P2 advisories — all 6 P2 advisories fixed before final verification).

## Verification

- All verification commands, exact head SHA, and visual evidence receipts are recorded in the pull request description upon final verification on HEAD.
- `NOT RUN:` Rust `cargo test` (zero `crates/` files modified).
