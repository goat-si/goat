# Web browser job red after the desktop redesign

Opened 2026-12-07. Base: `59d5f16a5f1` (goat2). Culprit: `d4751eb9fb3` (desktop redesign squash).
Last green: `d14a86a70f` (CI run 47701450388). Red: runs 47704884226 (`d4751eb9fb3`), 47707868067 (`19485be20cc`),
probe run 47709199152 (`8fc8e1cb227`): 29 failed browser tests in 14 files, plus the agents 60 fps gate
(46.5, 47.7 and 41.6 fps against a 55 fps floor).

## Causes (observed by reading `d4751eb9fb3` and reproducing locally)

- **Zero-height thread frame in tests.** `apps/web/src/threads/ThreadFrame.tsx` changed its inner box from a fixed
  1440x900 to `100%`; the outer `[data-frame]` gets its height only from `apps/web/src/app.css` (`100vh !important`),
  which production loads in `apps/web/src/main.tsx`. Tests that mounted ThreadMode without `app.css` got a 0px frame:
  no timeline rows (minimap gutter read 0), overlapping controls intercepting clicks (details toggle, composer editor),
  missing Agents buttons. Fix: those tests import the production stylesheets. No product change.
- **Queue rendered inside the composer card (product regression).** The redesign moved the card rim, fill and float
  onto `ComposerSurface.Host`, which also holds the banner dock, so attached banners (queue, goal, tasks) sat inside
  the card and the card grew by the queue's height. It also dropped `--chat-composer-drawer-inset`, which
  `ComposerBanner` uses for its width, so attached banners spanned the full card. Fix
  (`apps/web/src/v1/components/chat/ComposerSurface.tsx`): restore the 22px inset on Shell; while a banner is attached,
  Host goes transparent and Main paints the same card (rim as a 1px ring so layout does not shift), as GOAT 1 does.
- **Agent detail header lost task and metadata (product regression).** Restored in `apps/web/src/agents/AgentDetail.tsx`.
- **Tests that asserted the old UI.** Full View now shows its label; the composer has no pseudo-element outline
  layers; native progress lives behind the redesigned work log; rail hover applies with a 0ms transition, so the
  rail test now reads the resting fill before hovering.
- **Order-dependent banner test.** A draft typed in one ComposerStatusBanners test stayed in the module-level draft
  store and turned Stop into Send (the redesign's single action slot) in a later test; the file now resets the store.
- **Frame-rate gate contention.** Vitest 5.1.2 applies `VITEST_MAX_WORKERS` after `fileParallelism: false` and
  `--no-file-parallelism`, so with CI's `VITEST_MAX_WORKERS=6` the browser-perf files ran six tabs at once (step
  duration 78s against about 180s of file time). `e07a5219e38` (landed separately) clears the variable when
  `--no-file-parallelism` is passed; observed locally on top of it: two 3s perf files take 6.6s with
  `VITEST_MAX_WORKERS=6` (3.5s before). The agents scroll gate held 60 fps locally, including 6x CPU throttling
  and software rendering. Inferred: the redesign made the concurrent perf files heavier and serial runs remove
  that contention. CI on this branch is the proof.

## Verification

- 15 browser files (the 14 red ones plus all composer files): 56 passed locally.
- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`: passed.
- NOT RUN: full browser suite locally (CI Web browser job on the PR runs it), packaged app visual check.
