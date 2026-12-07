# Composer chips hug their truncated text

## Goal
An inline composer chip with a long label (thread, file, tab, app) is a box that ends at its ellipsis, no wider than
24rem, with its selection ring and click area on that box and typed text right after it; the full text stays in its
tooltip or accessible name (owner report 2026-12-07, goat-si/goat#4265).

## Baseline & Audit Evidence
- Baseline `origin/goat2` 021cb60d70. Observed (Chromium, 852px composer): a thread chip's visible box was clamped to
  384px with the title cut, but its wrapper (selection ring, click area) was 756px; file / tab / app chips had no working
  max at all (a long file name made a 1161px chip that overflowed the composer and pushed text to the next line).
- Inferred from code: `apps/web/src/v1/seam/goat2/composer/composerChipNodes.tsx` wraps every chip in an `inline-flex`
  NodeViewWrapper with no max width; the chip's `max-w-full` / `max-w-[min(24rem,100%)]` cannot resolve against that
  shrink-to-fit wrapper, so the wrapper sizes to the full label.

## Decisions
- The wrapper gets `max-w-[min(24rem,100%)]` (the thread chip's own max, DESIGN.md INLINE-THREAD-REF-01); the chip and its
  truncating label then fit the same box. Lifted `ContextChip.tsx` is unchanged.
- Tooltips: app chips gain `title` (their full label), tab chips show title and URL; thread chips keep no native title
  (INLINE-THREAD-REF-01, `inlineThreadChip.test.tsx`) and carry the full title in `aria-label`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_composer_chip_hug | lane FC | chip wrapper max width + tooltips + test | see the PR (2026-12-07) |

## Verification Proofs
- `ComposerChipWidth.browser.test.tsx` (4 chip kinds): all failed on 021cb60d70, pass after.
- composer / chat / threads unit tests and composer chip browser tests pass; `composerUploads.browser.test.tsx` failed once
  in a parallel batch and passes alone with and without this change (14/14 each).
- NOT RUN: full CI lanes (manual batch only); packaged-app visual check; phone (mobile chips are separate code).

## Open Gaps
None.
