# Drag a nested thread to the top level

## Baseline and scope

At `37178cb2333dad7348abc81d5b99fe5f02f4019e`, `apps/web/src/components/sidebar/useThreadContextDrag.ts:186` only tested row keys. The menu already sent a null parent. GOAT 1 at `bd37d35b333b06b79ef3de8c69716730300e1510`, same path at lines 98–105, hands outside-list drops to context. The reverse display move is new to GOAT 2.

## Decisions

On `goat/71e710f6`, implementation `895fbd7203e54d08f53b2b7d5e62bc38f1ae4e2d` keeps the document sensor and existing pin sort path. Only a movable nested source activates the header overlay. Its project, section headers and list whitespace accept the same move. Invalid rows never fall through to whitespace. The stable callback checks current permission and ancestry at release. Drag feedback updates the existing ghost and target elements without React state in the list.

The plan audit identified shelf navigation keys and project action buttons as ambiguous targets. Explicit headers take precedence over shelf keys, while sibling controls remain excluded. A first dark capture exposed the underlying controls through the selection tint. The final dock has an opaque surface and the evidence waits for finite row animations to finish.

## Verification

- Before implementation, the new nullable-target unit case failed and seven Chromium cases failed on the absent drop zone.
- During implementation, `pnpm --filter @goat2/web test threadContextDrag threadParent pinnedThreadContextDrag` passed 28 tests. The final source ran all 13 Chromium cases in `threadDisplayParent.browser.test.tsx` at double pixel density, including the real Threads shelf gesture, a narrow dock, wide nesting, cancellation and composer delivery.
- Static UI lint passed the changed styles and header and ghost components. Scanning the whole stylesheet also flags the existing green launch-status dot at `apps/web/src/sidebar/sidebar.css:25`, reproduced on the baseline. Copy lint passed.
- Exact PR head checks and the six before, drag and dropped images are recorded in the pull request.

## Check follow-up

At `1902a07d8281ddb77cafba0db19e653e5b5b124a` the initial independent review found no P0/P1. It flagged user-defined section toggles and a shared coordinate used for Mux. Marked the toggles and kept label placement separate from the real pointer.

The initial terminal-drawer first frame exceeded its gzip budget by 844 bytes. Moved the search-only results and their virtual renderer into one deferred surface, preloaded on search focus with an inline retry on failure. The limit stayed fixed. A first split missed the synchronous search test because the new chunk had not arrived. The header suite now exercises preloaded results, the virtual search suite waits for a cold import, and Chromium searches the 1,500-card fixture and exits with Escape. Observed 51 unit tests and 13 browser tests passing, and a 2,959,563-byte terminal-drawer first frame under the 2,960,000-byte ceiling before the final test-only change.
