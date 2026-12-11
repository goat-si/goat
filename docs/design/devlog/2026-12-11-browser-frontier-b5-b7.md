# Browser Frontier B5–B7

Date: 2026-12-11
Base: `f06fd3072ba` (`origin/goat2`)

## PR 1 — B5: Frame/DOM Depth, Observe Diff Wire, Element States & Role Matching

### Implemented
- **Recursive depth `>= 2` OOPIF routing & persistent `Target.setAutoAttach`**:
  - `apps/desktop/src/preview/automation/OopifRouting.ts`: recursive `Target.setAutoAttach` across non-sensitive child iframe sessions up to `OOPIF_MAX_DEPTH = 5` and `OOPIF_MAX_IFRAMES = 100` (`OOPIF_MIN_EDGE = 10`), parent-origin inheritance for `about:blank`/`about:srcdoc`, cumulative ancestor viewport offset summation in `readLiveOffset`, top-down ancestor `DOM.scrollIntoViewIfNeeded`, safe in-process subframe registration inside OOPIFs, and removal of per-call `Target.setAutoAttach(false)` / `Accessibility.disable` thrash.
  - `apps/desktop/src/preview/automation/Observation.ts`: `keepAutoAttach` support and preservation of valid nested child `frameId`s during OOPIF stitching.
- **Raw CDP Closed Shadow DOM piercing with sensitive-origin fencing**:
  - `apps/desktop/src/preview/automation/ObservationDraftBuilder.ts`: pierces closed shadow DOM on non-sensitive origins via CDP `DOMSnapshot` with full sensitive-field classification, `sensitiveValues` collection, and typed-value AX name protection; retains fail-closed `omitted: "closed_shadow"` on sensitive, fenced, or opaque origins.
  - `crates/goat2-host-screen/src/direct_cdp/pierce.rs`, `ops.rs`, `ops_input.rs`: Raw CDP `DOM.getDocument({ depth: -1, pierce: true })` closed-shadow element observation for non-sensitive origins using collision-free `CLOSED_SHADOW_ID_OFFSET` and `DOM.getContentQuads` / `DOM.scrollIntoViewIfNeeded` point resolution, while fencing sensitive origins as `omitted: "closed_shadow"`.
- **Revived `ELEMENT_STATES` + paint-order occlusion culling**:
  - `apps/desktop/src/preview/automation/ObservationElementMeta.ts`, `ObservationDraftBuilder.ts`, `Manager.ts`, `AutomationPorts.ts`, `AutomationPortsContract.ts`: requests `includePaintOrder: true, includeDOMRects: true` and layout viewport metrics, performs bounded descending paint-order occlusion culling (`MAX_OCCLUSION_OVERLAYS = 5_000`), revives `offscreen`, `occluded`, `focused`, `active`, `pointer`, `mixed`, `disabled`, `checked`, `selected`, `expanded`, `collapsed`, `readonly`, `required`, `invalid`, `modal`, exposes `canvas` elements, and extends `ACCESSIBILITY_WARM_MS` to 30 s.
- **`observe()` delta-only diff wire**:
  - `crates/goat2-host-screen/src/screen/tabs/observation.rs`, `tabs.rs`, `crates/goat2-screen-cell/src/prelude.js`: transmits only added/changed elements + `removedIndices` (`deltaOnly: true`) when `baseObservationId` matches, eliminating 64 KiB budget thrash on large pages; merges deltas into the cell's per-target observation cache so unchanged `obs.ref(n)` handles remain valid; enriches `render_element_body` (`[size=WxH]` for canvas, `selected`, `required`) and preserves `states`, `level`, `href`, and `field` on element entries.
- **Unified `getByRole` RegExp, state filters, NFC normalization & role selector matching**:
  - `crates/goat2-screen-cell/src/protocol/engine.rs`, `prelude.js`: captures `__guestRegExpPrototype`, validates and serializes bounded `RegExp` patterns (<= 256 chars, safe flags `imsu`), adds `checked`/`disabled`/`expanded`/`selected`/`pressed`/`level`/`includeHidden` filters to `getByRole`, supports `RegExp` in `getByText`/`getByLabel`/`getByPlaceholder`/`filter({ hasText })`, applies Unicode NFC normalization, and traverses open Shadow DOM and same-origin iframes in `__buildLocatorEvalExpr` without tripping the evaluate guard.
  - `apps/desktop/src/screen/ScreenTabRoleMatch.ts`, `ScreenTabVerify.ts`, `crates/goat2-host-screen/src/direct_cdp/ops_input.rs`: unified role selector matching (case-insensitive NFC substring default, `s`/`exact`, and `/pattern/flags` regex).

### Verification (PR 1 — B5)
- `node --test apps/desktop/src/preview/automation/{ObservationDraftBuilder,Observation,BrowserOopifHotfix,BrowserOopifSecurityFixes,BrowserFrontierB5}.test.ts apps/desktop/src/screen/ScreenTabVerify.test.ts`: 62 passed, 0 failed.
- `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo test -p goat2-screen-cell`: all unit and integration suites passed (42 + 54 + protocol + goat_run).
- `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo test -p goat2-host-screen --lib -- b5_ nth_first_last_and_filter text_label_placeholder direct_cdp::pierce direct_cdp::ops_input`: 13 passed, 0 failed.
- `pnpm -r typecheck`: passed across all 16 workspace projects.
- `cargo fmt --check`: passed.
- `python3 scripts/check-layers.py --manifests`: 54 crates, 0 violations.
- `NOT RUN`: full cross-platform `scripts/ci-full.sh` (deferred to post-merge coordinator wave per repository rules).
