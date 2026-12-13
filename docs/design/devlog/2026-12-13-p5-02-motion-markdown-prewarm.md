# 2026-12-13 — P5-02 §2.5 + §2.6: `@goat2/motion`, MotionClock, CJK-safe word reveal, finalized-markdown bypass and prewarm

- **Scope:** PRD Part 5-02 §2.5 [P0 DOM-01] (layout-free motion core, shared MotionClock, grapheme-safe
  StreamingWordReveal, AnimatedHeight removal, off-screen transcript row skipping) and §2.6 [P1 H2-#10] (finalized
  assistant messages skip streaming-only markdown work; one idle markdown + highlighter prewarm). Web/Desktop only.
- **Base:** `origin/goat2` @ `f5ffafa725` (RED recorded on `6b22610466`). Branch: `goat/62521235`. Class C3 (new workspace package, UI behaviour).
- **Boundaries:** `apps/mobile` untouched (it keeps reading `MOTION_TOKENS` and `createWorkShimmerArbiter` from
  `@goat2/client/motion`); zero lines under `crates/`; no contracts or host change.

## Decisions

1. **`packages/motion` (`@goat2/motion`) is the motion core.** `scripts/frontend-layers.json` already declared it an
   L2-leaf that the L1 client may not import, so the core moved out of `@goat2/client` instead of being re-exported
   from it: `idleGovernor`, `textReveal`, `mediaReveal` moved; `tokens` and `shimmerArbiter` were copied, and
   `@goat2/client/motion` now exports only what mobile reads. `apps/web/src/motion/motionCoreParity.test.ts` pins the
   two copies (tokens deep-equal, same shimmer owner sequence) until mobile adopts `@goat2/motion`. The package
   imports nothing and its tsconfig has no DOM lib; `src/layoutFree.test.ts` also rejects package imports and layout
   or DOM identifiers.
2. **MotionClock** (`packages/motion/src/motionClock.ts`): one display-frame request for all scheduled frame work,
   time measured from `startTime` 0 (performance.now = the document timeline origin), rest after 20 s without a
   motion delta or user activity, and no frame requests at all while resting, hidden or under reduced motion; a delta
   never wakes a hidden page or reduced motion. Its API holds only what production uses (`schedule`, `markDelta`,
   `markActivity`, visibility, reduced motion, snapshot). The idle governor's `markActivity` is O(1) with one
   pending timer that re-arms for the remainder, so a burst of per-word deltas costs no timer churn.
   Web (`apps/web/src/motion/motionClock.ts`): every `animationstart` (word fades included) is a delta, phase sync of
   infinite CSS animations (`startTime = 0`) runs as one task in the clock's shared frame, and `markMotionDelta()` is
   called by ChatMarkdown's existing MarkdownSource effect for the streaming tail, so any streamed markdown (code,
   formatted text) keeps ambient motion awake. Before, only user input reset the 20 s rest, so a long answer froze its
   working shimmer at 20 s. `transitionstart` is not a delta (hover transitions would keep motion awake).
3. **Grapheme-safe reveal** (`packages/motion/src/graphemes.ts`, `textReveal.ts`): segments, the fade start, stream
   arrivals and the selection hold start snap to grapheme cluster starts (`Intl.Segmenter`, built-in UAX #29 subset as
   fallback, and an O(1) `isGuaranteedBoundary` fast path when neither side of an offset can join under UAX #29).
   Spaceless-script ranges add conjoining jamo, vertical/compat/small forms and CJK Ext B+, and drop variation
   selectors and half marks. Hangul still fades per syllable. `StreamingWordReveal`'s word spans carry
   `data-goat-reveal-offset` (offset in the HAST text value), so the selection hold reads one attribute per boundary
   instead of walking the text; a token append never reads the DOM. Clusters extended after the 350 ms settle window
   carry `data-goat-reveal-settled` so already-painted bases stay at opacity 1 instead of blinking. "HAST offset" in
   this PR means exactly that; no keys change.
4. **AnimatedHeight removed.** WizardPanel renders its body plainly: animating the height between two steps needs
   measured heights (the old component read them on every resize), so step changes now resize at once. Disclosures
   inside a wizard fold with DisclosureFold (Publish repository "Advanced"). `holdHeight` existed to stop the ACP
   registry step shrinking to its spinner while a search ran; the search now keeps the previous results listed,
   dimmed, `aria-busy` and not addable until the new ones arrive, and the dead `isRegistryLoading` /
   `onLoadingChange` plumbing (one layout effect) is gone. The `[data-slot="animated-height"]` CSS and the lift
   manifest entry went with it; the lattice allowlist entry for `wizard.tsx` was pruned (2 -> 1).
5. **Transcript row skipping (A11)** (`apps/web/src/timeline/rowVisibility.{ts,css}`). LegendList 3.3.5 with
   `recycleItems=false` keys each container by item (a reused container remounts its row) and leaves unassigned
   containers empty, so the far mounted rows are pins (first/last message, a held selection, playing audio, a citation
   target) and containers not yet reused. Rows use `content-visibility: auto`, not `hidden`: `hidden` would drop the
   heading pins from the accessibility tree and break selection, focus and citation focus; `auto` skips the same
   off-screen rows while the browser keeps them focusable, selectable, findable and accessible. The rule sits on each
   row's full-width `.messages-timeline-row-frame` (direct child of LegendList's paint-contained container), not on
   the narrower `[data-timeline-row-id]` inside `.chat-content-lane`, so wide assistant tables extending into the right
   gutter are never clipped. A frame skips only after it was laid out: every frame records its rendered height
   (`contain-intrinsic-block-size: auto 90px`) and the first IntersectionObserver callback for it (after layout) marks
   it `data-row-laid-out`, so LegendList never measures the 90 px placeholder. Live rows (streaming message, working,
   thinking, live work, full-screen MCP app row), any frame holding `:fullscreen` or `[data-fullscreen="true"]`, and
   every frame while thread find is open or a citation is positioning never skip. Ref callback with React 19 cleanup,
   no new effect.
6. **H2-#10.** Measured first (jsdom probe, 40 messages, 138 KB, not committed): finalized first mount 414 ms, cached
   remount 297-319 ms, remount of a reply that streamed this session 385 ms (the stream cached its blocks one by one,
   the remount asked for the whole text and parsed it again), and 160 `isClosedCodeFence` calls per remount. The
   paragraph reveal check never ran on formatted paragraphs and is not claimed. Changes: a finalized reply whose
   `streamingId` streamed this session keeps its split blocks on remount (`streamedThisSession`, read in the
   `useState` initializer), so every block hits the parse cache (when the reply splits; text with document-wide
   syntax renders whole as before); the incomplete-fence check is cached per HAST node (cached element trees keep
   their nodes); the paragraph eligibility check runs only when a reveal can run. Live-html visual ids now use the
   offset in the whole message (`live-html:<id>:0:<offset>`), so a visual has the same id split or whole and saved
   visuals are found again after a reload; whole-mode ids are unchanged.
7. **Prewarm** (`apps/web/src/markdownPrewarm.ts`): after the first frame (both main app and `/popout/thread/`
   windows), one `requestIdleCallback` (timeout 4 s; one 1 s timeout where it is missing) imports ChatMarkdown and
   parses a sample with the assistant plugin set (`breaks`, or `mathBreaks` when math rendering is on) and creates the
   shared highlighter for TypeScript. Nothing heavy is imported statically, so the entry chunk does not grow.
   Trade-off: the prewarm holds no highlighter lease, so the P14-6 reclaim frees the highlighter if nothing uses it for
   30 s; the parser and module warm-up remain.

## Audits

| Gate | Reviewer | Verdict | Resolution |
|---|---|---|---|
| A round 1 | Grok 4.7 (codex, xhigh) | FAIL, 6 P1 | Row margin vs LegendList draw distance and pins; selection offsets / optional chaining; markDelta vs reduced motion; layout-free test vs relative imports; prewarm static highlighter import; RED proof via unchanged paths. All folded (plan unit table). |
| A round 1 | Opus 5.5 (codex, xhigh) | NEAR-PASS, 2 P1 | H2-#10 retargeted from a measurement; `sourceOffset` dropped and "HAST offset" narrowed. |
| A round 2 | Opus 5.5 | PASS | New P2s folded: live-html id split vs whole; row-skipping test proves measurement in Chromium. |
| A round 2 | Grok 4.7 | FAIL, 1 P1 | `content-visibility: auto` on a never-rendered off-screen row would store 90 px: rows arm only after their first layout. |
| C round 1 | Opus 5.5 (codex, xhigh) | FAIL, 1 P1, 2 P2, 3 P3 | P1: moved `content-visibility: auto` to full-width `.messages-timeline-row-frame` + gutter hit-test browser proof. P2: added multi-block `live-html` id split/whole test and unconditional `[data-fullscreen="true"]` + `fullscreenAppRowId` exemption. P3: added O(1) grapheme fast path, nearby-row browser assertion, and lockfile check. |
| C round 1 | Grok 4.7 (codex, xhigh) | PASS, 0 P0/P1, 3 P2 | Folded all 3 P2s: O(1) grapheme boundary fast path, `data-goat-reveal-settled` no-blink for clusters grown after 350 ms window, and `/popout/thread/` markdown prewarm. |
| C round 2 | Gemini 4 Neon (antigravity) | PASS, 0 P0/P1/P2, 2 P3 | Verified all Round 1 fixes + full diff on `e7c20388cb` (all 39,124 `isSimpleClusterUnit` BMP units cross-checked vs `Intl.Segmenter`, 0 mismatches). Folded both P3 doc nits (`rowVisibility.ts` JSDoc and devlog base SHA). |

## Verification

RED on `origin/goat2` `6b22610466` with only the new tests added (same import paths as HEAD):
`vitest --project unit src/motion/motionClockDeltas.test.ts src/motion/streamingWordRevealGraphemes.test.tsx
src/components/chat/ChatMarkdownFinalizedRemount.test.tsx`: 9 failed. The controller rested at 20 s while animations
kept starting; word spans started with U+3099, U+FE0F, ZWJ, U+1F3FF, conjoining jamo and U+0301; a reply streamed
this session parsed again on remount (1 toJsxRuntime call); a finalized remount ran 3 fence checks.

Green on HEAD: recorded in the PR with the head SHA (motion package, client, web unit, web browser, typecheck,
ratchets, oxlint, i18n, lattice, entry bundle, discipline).

- Owner instruction for this task: Fast CI only, 0 `ci:*` labels (it overrides AGENTS.md's 2026-12-13 opt-in-label
  rule for this PR). The browser-project tests (row skipping, motion, timeline) ran locally in Chromium on the head;
  `NOT RUN:` the full-suite "Web browser" CI job.
- `NOT RUN:` Rust tests (no `crates/` change); mobile simulator (no `apps/mobile` change).

## Open

- Mobile adopts `@goat2/motion` (Reanimated) and `@goat2/client/motion` goes away with the parity test.
- `markMotionDelta` fires while the streaming tail is mounted; a stream virtualized out of view does not keep
  ambient indicators elsewhere awake past 20 s.
