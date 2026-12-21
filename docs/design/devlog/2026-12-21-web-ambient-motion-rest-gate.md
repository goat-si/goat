# Web ambient motion rest gate (lane L6, P1-5)

## Goal
An idle GOAT 2 window stops animating. Running indicators (a working bot's active-work dot, terminal spinners and
pulses, setup and memory spinners, onboarding skeletons, the read-aloud wave) pause 20 s after the last real motion
delta or input and while they are off screen or the page is hidden, so the Renderer and GPU Helper go quiet while bots
keep working in the background.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `2da68aee7d` (2026-12-21).

- Reported (lane brief, live Nightly profile): Renderer at 574 MB with the main thread 19% busy, and GPU Helper at
  225 MB using 5-15% CPU while bots run.
- Inferred from code at `2da68aee7d`:
  - `apps/web/src/motion/motionClock.ts:146-150`: `onAnimationStart` called `clock.markDelta()` for every
    `animationstart` in the document, infinite loops included. A running bot re-mounts its spinner or dot often, so
    the 20 s rest timer kept resetting and `html[data-motion-rest="true"]` never engaged. Every start except
    `goat-word-reveal` also scheduled a full `document.getAnimations()` scan (`:74-86`).
  - Eight infinite loops were missing from the rest list (`apps/web/src/motion/motion.css:100-126`) and had no
    `animation-play-state: var(--visible-animation-state, paused)`: `.bot-active-work-dot`
    (`bot-home/botChatPolish.css:732`), `.goat-mux-spinner` (`mux/mux.css:493`),
    `.goat-terminals-dot[data-status="working"]` (`terminals/terminals.css:285`), `.memory-dream-spinner`
    (`settings/memory/memoryStyles.css:108`), `.goat2-setup-spinner` (`settings/setup/setupChecklist.css:99`),
    `.welcome-provider-skeleton` and `.welcome-provider-progress-indeterminate`
    (`onboarding/welcomeProviders.css:135,257`), and `.read-aloud-wave-bar` (`speech/readAloud.css:38`).
  - Audit of every `infinite` animation in `apps/web/src/**/*.css`: everything else was already gated, through
    the visibility variable, a `motion.css` rest selector (`[data-spin]`, `.fleet-graph *`, the Tailwind
    `animate-*` patterns) or a declared `paused` state (Ghostty cursor blink). The live voice orb and panel
    (`voice/liveVoiceOrb.css`, `voice/liveVoicePanel.css`) stay ungated on purpose.

## Decisions
- (lane) An `animationstart` whose computed `animation-iteration-count` for that animation name is `infinite` is
  no motion delta. One-shot animations still call `markDelta()`. `goat-word-reveal` takes a fast path with no
  style read because streaming fires it once per word.
- (lane) Phase alignment scans only the elements whose loops started since the last shared frame (`clock.schedule`
  already coalesces to one frame). It falls back to one document scan past 32 elements or for a pseudo-element
  start. Starts during rest are ignored, and one document scan runs when the clock goes from paused or resting back
  to active, which re-aligns loops the rest paused.
- (lane) Outside the brief's owned files: `var(--visible-animation-state, paused)` falls back to `paused`, so each
  indicator would freeze unless its element (or an ancestor) is registered with `observeVisibleAnimation`. One-line
  `ref={observeVisibleAnimation}` wiring was added in `BotActiveWorkPill.tsx`, `TerminalPaneChrome.tsx`,
  `StatusDot.tsx` (Working only), `MemoryDreamingBar.tsx`, `SetupChecklistDialog.tsx`, `WelcomeProviders.tsx`
  (skeleton, and the bar only while indeterminate) and `ReadAloudButton.tsx` (on the wave, whose bars inherit the
  variable).
- (lane) No `will-change` variable was added to these rules. Most of them animate opacity, and the helper's running
  value is `transform`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/web-ambient-motion-rest-gate` | lane L6 | apps/web motion rest gate | branch tip, off `2da68aee7d` (2026-12-21), not merged |

## Verification Proofs
On the branch tip, observed 2026-12-21:
- New tests failed first. On `2da68aee7d` code, `motionClockDeltas.test.ts` had 2 of 5 tests failing (rest never
  engaged, document-wide scan), `motionCss.test.ts` had 2 failing (8 ungated selectors), and the new
  `motion.browser.test.tsx` Chromium case failed (`expected null to be 'true'`).
- `npx vitest run --project unit --project unit-compiled src/motion src/bot-home src/mux src/terminals
  src/settings/memory src/settings/setup src/onboarding src/speech src/lib/visibleAnimation` -> 127 files, 873 tests
  passed (before the test-only fix for parameter-property syntax). `src/motion` re-run after it: 4 files, 23 tests passed.
- `npx vitest run --project browser` on the motion, micro-motion, ReadAloudButton and WelcomeProviders browser suites
  with a local Chrome (`GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH`) -> 4 files passed. `motion.browser.test.tsx`
  alone -> 8 tests passed.
- `pnpm typecheck` (apps/web) -> exit 0. `pnpm check:ratchets` -> exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: see the PR or report for the result on the final head.
- NOT RUN: a live Nightly profile after the change (Renderer/GPU Helper CPU); the full apps/web unit and browser suites.

## Open Gaps
1. Two loops are injected from TypeScript into shadow DOM or iframe content that `motion.css` cannot reach:
   `goat-tree-spin` in `apps/web/src/pierre-tree-theme.ts:17` and `goat-tab-pulse` in
   `apps/web/src/lib/liveVisual/liveVisualShell.ts:223`. Next step: give each its own rest or visibility gate in
   the owning lane.
2. Confirm the CPU drop with a live Nightly profile on a machine with running bots.
