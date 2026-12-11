# Tailwind @source coverage to zero (KNOWN_UNSCANNED_TAILWIND 20 -> 0)

## Goal

The 20 Tailwind classes that 9 GOAT 2 web files wrote but Tailwind never generated (`KNOWN_UNSCANNED_TAILWIND` in
`apps/web/scripts/check-web-flat.mjs`, measured in [2026-12-11-web-flat-guards](./2026-12-11-web-flat-guards.md))
are generated and apply as written, and the list is empty while its dual-pass coverage check stays on.

## Baseline & Audit Evidence

Baseline `origin/goat2` f06fd3072b (2026-12-11).

- Cause (read): `apps/web/postcss.config.js` turns Tailwind's source detection off (`source(none)`) and adds one
  `@source` per `lifted` and `seam` entry of `apps/web/v1-lift-manifest.json`. The 9 files were in neither list.
  There is no glob to widen; the manifest is the scan list.
- Seam side effects (read): `SEAM_WEB_FILES` also feeds the `v1-seam-pkg-v1-imports` ratchet and the
  untranslatable-`gt()` list. None of the 9 files imports `@goat2/shared` or `@goat2/client-runtime` or calls
  `gt`/`msg`/`<T>`, so neither moves.
- Boundary (observed, Playwright on the Vite fake host, scenes `agents-running`, `2R-1`, `1NEM-1`): every element that
  carries one of the classes renders inside `[data-v1]` (the rail Media icon, the Agents panel rows, the agent
  detail transcript fades, the side chat Send to main button, the context ring in a thread and in Bot chat), and so do
  all timelines, where `MediaGenCard` renders (`TimelineWorkEntryRow` -> `ViewedToolImages`).
- `AgentTimelineSection.tsx` has no production importer (only its browser and performance tests), so its
  `group-hover/agent:block` and `AgentListRow`'s row classes matter only there.

## Decisions

- Fix by listing the 9 files in `seam` (sorted), the fix the guard prescribes; `KNOWN_UNSCANNED_TAILWIND` becomes
  `Object.freeze({})`. The check and its tests are unchanged and still fail on any new drop.
- Leave the 757 test files the manifest already lists (58 lifted, 699 seam) in the scan: excluding them measured
  -2,396 B raw / -284 B gzip on `index-*.css`, too small to widen this change.

## What each restored class does (checked against intent)

| File | Classes | Effect now |
|---|---|---|
| `media-gen/MediaGenCard.tsx` | `group-hover/media:*`, `group-focus-within/media:*`, `max-w-[32rem]`, `max-h-[24rem]` | The Inspect / Open in Studio overlay shows on hover and keyboard focus (before: opacity 0 and no pointer events, unreachable); card <= 512px, direct image/video <= 384px tall (before: 672px wide, a 1024x1280 image 840px tall). Matches the card's own comment ("actions on hover"). |
| `agents/AgentTranscript.tsx` | `from-background` | The top and bottom edge fades draw (before: transparent to transparent). |
| `agents/AgentDetail.tsx` | `w-11/12` | Loading skeleton line at 11/12 width like its siblings (1/4, 5/6, 1/3, 2/3). |
| `agents/AgentsVirtualList.tsx` | `focus-within:*`, `max-w-28` | Search field focus ring; provider label capped at 112px with its `truncate`. |
| `agents/AgentListRow.tsx` | `min-w-4`, `group-focus-within:opacity-0` | Time cell >= 16px; the time hides while the row action has focus, as it does on hover. |
| `agents/AgentTimelineSection.tsx` | `group-hover/agent:block` | Avatar tooltip shows on hover (component used only by tests). |
| `media-gen/RailMedia.tsx` | `size-[15px]` | 15px, the size `svgProps` already set through width/height: no visible change. |
| `threads/ContextUsageRing.tsx` | `transition-[stroke-dashoffset,stroke]`, `duration-500` | Progress arc animates over 500ms (`motion-reduce:transition-none` still off for reduced motion). |
| `threads/thread-mode/useMainComposerBridge.tsx` | `hover:bg-black/[0.04]` | Generated, but the button's inline `background: "transparent"` still wins, so hover shows no fill (observed). Unchanged behavior; see Open Gaps. |

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-tailwind-source-coverage-zero` | Tailwind coverage lane | `apps/web/v1-lift-manifest.json`, `apps/web/scripts/check-web-flat.mjs`, this entry | see PR (2026-12-11) |

## Verification Proofs

- `node apps/web/scripts/check-web-flat.mjs`: exit 0 with the list empty; `node --test apps/web/scripts/check-web-flat.test.mjs`:
  10 pass, 0 skipped (the coverage test ran against the real `postcss.config.js`).
- `pnpm --filter @goat2/web build`: `index-*.css` 768,984 -> 771,606 B (+2,622 raw), 96,191 -> 96,390 B gzip -9 (+199);
  every other CSS asset byte-identical. Rule diff: 24 added rules are exactly the 20 classes (variants split by
  `@media (hover:hover)` / `@supports`), all under `:where([data-v1])`; the 2 "removed" rules are the same
  `group-hover/*` selector lists regrouped.
- Before/after on a scratch page rendering the real `MediaGenCard` in a `V1Boundary` through the same Vite and PostCSS
  pipeline: base manifest card 672px, image 840px, overlay opacity 0 on hover and focus; this branch 512px, 384px,
  overlay opacity 1 with pointer events on hover and focus.
- `pnpm -r typecheck` exit 0.

## Open Gaps

- P3: `useMainComposerBridge.tsx` Send to main button: inline `background: "transparent"` overrides
  `hover:bg-black/[0.04]`, and its `dark:` variant never activates (GOAT 2 sets no `.dark`); a token-based hover would
  need a design decision.
- P3: `AgentTimelineSection.tsx` has no production importer; whether it is still needed belongs to the agents owners.

