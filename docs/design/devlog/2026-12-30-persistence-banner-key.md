# Persistence banner key collision

## Goal
A thread in Persistence mode shows one status banner however often its queued messages change (#7974).

## Baseline & Audit Evidence
Baseline `204e1710d3fad841c77f9ff73c922c7304b53927`.

- Observed: `apps/web/src/composer/PersistenceComposerBanner.tsx:16` and
  `apps/web/src/threads/thread-mode/ThreadColumn.tsx:639` used the bare thread id as their React key, and
  `ThreadColumn.tsx:838` renders both in one fragment.
- Observed: in the real `ThreadColumn`, 12 queue updates left 13 persistence banners and logged 12
  "Encountered two children with the same key" errors.
- Inferred from code: `ComposerBanner.Attachment` is a plain `div` with no portal or registry, so there is no
  registration to guard. The desktop app shows this web composer, so it had the same bug and gets the same fix. iOS
  and Android draw the persistence status and the queue in separate fixed slots and do not have it.

## Decisions
- Each keyed banner in the composer slot has its own prefix: `persistence-`, `queued-` and `banner-stack-`. The
  thread id stays in the key, so a thread switch still remounts the banner.
- `apps/web/src/app/BotChat.tsx` and `apps/web/src/composer/ThreadComposerBannerStack.tsx` had bare ids without a
  collision. They follow the same rule so that a later sibling cannot collide.

## Proof
All results below were observed on 2026-12-30 with the code of `035e9f23cc3dee39787528e463546a8c473f10fa`. The
pull request lists the results for its final head and holds the screenshots.

- `vitest run --project unit src/threads/planMode.component.test.tsx`: the new test "keeps one persistence banner
  while queued messages come and go (#7974)" fails on the baseline sources. With the fix all 32 tests pass.
- 14 unit files for the composer banners, the queue, `ThreadColumn` and `BotChat`: 143 passed.
- 3 browser files for the composer banners: 18 passed.
- Web typecheck, `scripts/check-discipline.ts`, `pnpm check:ratchets` and `pnpm check:parity`: passed.

NOT RUN: the full web unit and browser suites, the Playwright e2e suite, a packaged desktop build and the native
mobile suites.
