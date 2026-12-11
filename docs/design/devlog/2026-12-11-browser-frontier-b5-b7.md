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
  - `crates/goat2-host-screen/src/direct_cdp/pierce.rs`, `ops.rs`, `ops_input.rs`, `ops_wait.rs`, `tab.rs`: Raw CDP `DOMSnapshot.captureSnapshot` main-document-only closed-shadow observation with live `inputValue`/`textValue`, computed visibility and `-webkit-text-security` checks, full `redact::is_sensitive_field` + `blocked_hosts::is_blocked_host` + trailing-dot FQDN fencing, `remember_secrets`, collision-free `CLOSED_SHADOW_ID_OFFSET`, fail-closed caps, and `pierced_closed_nodes` admission check in `ops_input.rs`.
- **Revived `ELEMENT_STATES` + paint-order occlusion culling**:
  - `apps/desktop/src/preview/automation/ObservationElementMeta.ts`, `ObservationDraftBuilder.ts`, `Manager.ts`, `AutomationPorts.ts`, `AutomationPortsContract.ts`: requests `includePaintOrder: true, includeDOMRects: true` and layout viewport metrics, performs bounded descending paint-order occlusion culling (`MAX_OCCLUSION_OVERLAYS = 5_000`) with multi-box inline coverage check, revives `offscreen`, `occluded`, `focused`, `active`, `pointer`, `mixed`, `disabled`, `checked`, `selected`, `expanded`, `collapsed`, `readonly`, `required`, `invalid`, `modal`, exposes `canvas` elements, and extends `ACCESSIBILITY_WARM_MS` to 30 s.
- **`observe()` delta-only diff wire**:
  - `crates/goat2-host-screen/src/screen/tabs/observation.rs`, `request_input.rs`, `tabs.rs`, `crates/goat2-screen-cell/src/prelude.js`: transmits only added/changed elements + `removedIndices` + `elementOrder` (`deltaOnly: true`) only when the caller asserts `deltaCapable: true` with a cached matching `baseObservationId` and the observation is not truncated, eliminating 64 KiB budget thrash on large pages; tracks `level`/`field` metadata changes in `StoredTabObservationRow`; merges deltas into the cell's per-target observation cache (`observationHistory` + `__sharedObservations`) and fails safe on cache miss; enriches `render_element_body` (`[size=WxH]` for canvas, `selected`, `required`) and preserves `states`, `level`, `href`, and `field` on element entries.
- **Unified `getByRole` RegExp, state filters, NFC normalization & role selector matching**:
  - `crates/goat2-screen-cell/src/protocol/engine.rs`, `prelude.js`: captures `__guestRegExpPrototype` and individual trusted `RegExp.prototype` internal-slot flag getters (zero guest prototype getter / `Array.prototype.map` invocation, null-prototype copies), rejects catastrophic-backtracking ReDoS patterns in O(N), adds `checked`/`disabled`/`expanded`/`selected`/`pressed`/`level`/`includeHidden` filters to `getByRole`, supports `RegExp` in `getByText`/`getByLabel`/`getByPlaceholder`/`filter({ hasText })`, applies Unicode NFC normalization, and traverses open Shadow DOM and same-origin iframes in `__buildLocatorEvalExpr` without tripping the evaluate guard.
  - `apps/desktop/src/screen/ScreenTabRoleMatch.ts`, `ScreenTabVerify.ts`, `crates/goat2-host-screen/src/direct_cdp/ops_input.rs`, `ops_wait.rs`: unified role selector matching (case-insensitive NFC substring default, `s`/`exact`, and O(N)-validated `/pattern/flags` regex).

### Review R1 Fixes
- Resolved all 2 P0 and 7 P1 review findings plus P2 items:
  - Main-document-only `DOMSnapshot.captureSnapshot` closed-shadow piercing in `direct_cdp/pierce.rs` with live values, full `redact::is_sensitive_field`, `remember_secrets`, `pierced_closed_nodes` admission guard, and FQDN trailing-dot stripping across Desktop and `direct_cdp`.
  - Guest-realm isolation hardening in `prelude.js` (internal-slot RegExp getters, no `value.map`, `Object.create(null)` + `Object.defineProperty`, O(N) ReDoS validation in both `prelude.js` and `ScreenTabRoleMatch.ts`).
  - `OopifRouting.ts`: preserved intermediate in-process `parentFrameId` for sensitive-parent fencing, persisted `liveAttachedByTab` + detached sensitive/excluded OOPIFs on attach, and marked in-process subframes inside OOPIFs with `isInProcessAlias: true` so ancestor offset chains stay intact.
  - Gated `deltaOnly` on `deltaCapable && !truncated`, added `elementOrder` + `metadata_sig` for `level`/`field`, and wired `parse_role_selector_spec` into `direct_cdp/ops_wait.rs`.

### Review R2 Fixes
- Replaced heuristic regex complexity checks with a guaranteed linear-time O(|states| * |text|) Thompson NFA matcher (`MAX_NFA_STATES = 1024`, `MAX_CANDIDATE_MATCH_CHARS = 1024`, zero backtracking) in both `apps/desktop/src/screen/ScreenTabRoleMatch.ts` and `crates/goat2-screen-cell/src/prelude.js` (also resolving non-capturing `(?:...)` and named `(?<name>...)` groups and ensuring bracket-free evaluate-guard compliance).
- Hardened `apps/desktop/src/preview/automation/OopifRouting.ts` against same-site OOPIF navigation to sensitive subdomains: updates `liveAttachedByTab` on `Target.targetInfoChanged`, prefers fresh `frameTree` URLs over attach-time URLs while failing closed if either non-blank URL is sensitive, and re-verifies `childSnap.documents[0].documentURL` and `childFrameTree.frame.url` inside `readFrame` (detaching immediately if sensitive/opaque).
- Required `layout_of.contains_key(&i)` in Pass 3 of `crates/goat2-host-screen/src/direct_cdp/pierce.rs` so Chromium `display: none` nodes without layout entries are never emitted while still capturing hidden sensitive fields in Pass 2.

### Verification (PR 1 — B5, post-R2 fixes)
- `node --test apps/desktop/src/preview/automation/{BrowserFrontierB5,ObservationDraftBuilder,OopifRouting}.test.ts apps/desktop/src/screen/ScreenTabVerify.test.ts`: 31 passed, 0 failed.
- `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo test -p goat2-screen-cell`: all unit and integration suites passed (42 + 54 + protocol + goat_run).
- `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo test -p goat2-host-screen --lib -- direct_cdp::pierce direct_cdp::ops_input::tests::targets_parse direct_cdp::ops_wait::tests screen::tabs::tests::leapfrog`: 22 passed, 0 failed.
- `pnpm -r typecheck`: passed across all 16 workspace projects.
- `pnpm check:ratchets`: passed (0 regressions).
- `cargo fmt --check`: passed.
- `python3 scripts/check-layers.py --manifests`: 54 crates, 0 violations.
- `NOT RUN`: full cross-platform `scripts/ci-full.sh` (deferred to post-merge coordinator wave per repository rules).
- **Landed**: PR #5276 squash-merged to `origin/goat2` at `552e2015e14` (all 25 Fast CI checks green, 0 P0 / 0 P1 across review R1–R4).

## PR 2 — B6: Rich Editors / IME / NFC, Deterministic File Chooser, Canvas DPR & Lit Shadow DOM

Base: `552e2015e14` (`origin/goat2`)

### Implemented
- **Rich editors (ProseMirror / Monaco / CodeMirror / ContentEditable) + IME / Unicode NFC**:
  - `apps/desktop/src/screen/ScreenTabRichInput.ts`, `ScreenTabOps.ts`, `apps/desktop/src/preview/automation/AutomationPort.ts`, `AutomationPort.test.ts`: normalizes input text to Unicode NFC, converts `\r\n`/`\r` to `\n`, dispatches real `Enter` (`VK 13`) and `Tab` (`VK 9`) `Input.dispatchKeyEvent` sequences alongside `Input.insertText` runs, and admits `Input.imeSetComposition` on the closed CDP lease schema.
  - `apps/desktop/src/preview/automation/FileChooserAndInputs.ts`, `AutomationDomHelpers.ts`, `AutomationActions.ts`, `AutomationPortsContract.ts`: adds owner-realm `HTMLInputElement.prototype` value setter + React `_valueTracker` reset + composed `input`/`change` events for specialized HTML inputs (`date`, `time`, `datetime-local`, `month`, `week`, `color`, `range`), and refuses disabled `<select>`, disabled `<option>`, and `<optgroup disabled>` with `field_mismatch`.
  - `crates/goat2-host-screen/src/direct_cdp/ops_input.rs`, `js/set_value_by_id.js`, `js/select_option_by_id.js`: NFC-normalizes text and splits `\n`/`\t` into real `Enter`/`Tab` key events for `type_text` and `set_value` (including `contenteditable` `"rich_editor"` fallback), supports `<select multiple>` `values`, and refuses disabled `<select>`/`<option>`/`<optgroup>`.
- **Deterministic `Page.fileChooserOpened` interception**:
  - `apps/desktop/src/preview/automation/FileChooserAndInputs.ts`, `AutomationDomHelpers.ts`, `AutomationActions.ts`, `Manager.ts`: arms `Page.setInterceptFileChooserDialog({ enabled: true })`, clicks non-`<input type="file">` trigger center (after refusing missing/disabled triggers), awaits `Page.fileChooserOpened` (bounded to `min(3s, remaining)`), validates `mode === "selectMultiple"` for multi-file uploads, routes `DOM.setFileInputFiles` to the chooser's frame, and always disarms in `finally`.
  - `crates/goat2-host-screen/src/direct_cdp/{tab.rs,browser.rs,events.rs,ops_upload.rs,js/file_input_by_id.js}`: handles `Page.fileChooserOpened` (main and child frame sessions), falls back from non-input triggers (and closed-shadow triggers) to deterministic file chooser interception while refusing disabled inputs/triggers and single-only multi uploads, and always disarms with an independent cleanup budget.
- **Canvas DPR, pinch-zoom `visualViewport` scaling & mixed element/point drag**:
  - `apps/desktop/src/preview/Screencast.ts`, `AutomationActions.ts`, `AutomationPort.ts`, `AutomationPortsContract.ts`, `apps/desktop/src/screen/{ScreenTabExtras.ts,ScreenTabVerify.ts}`: reads `cssVisualViewport`/`cssLayoutViewport` from `Page.getLayoutMetrics`, returns `dpr`, `pageScaleFactor`, and `visualViewport` metadata, and maps screenshot coordinates through both DPR scale and pinch-zoom viewport offset in `toCssPoint`.
  - `crates/goat2-host-screen/src/direct_cdp/{ops.rs,ops_input.rs,ops_wait.rs}`: records `screenshot_scale` and returns `pixelWidth`, `pixelHeight`, `cssWidth`, `cssHeight`, `scale`, `dpr`, `pageScaleFactor`, and `visualViewport` from `screenshot()`; parses `Target::ScreenshotPoint` for `coordinateSpace: "screenshot"` / `observationId+regionId` and scales to CSS pixels in `ops_input.rs` and `ops_wait.rs`.
  - `crates/goat2-screen-cell/src/prelude.js`: removes the artificial `sourceIsPoint !== targetIsPoint` guard in `tab.drag(...)` so mixed DOM-element <-> `<canvas>` coordinate drags route cleanly through the host.
- **Lit / multi-level nested Shadow DOM + `<slot>` `tab.read()`**:
  - `crates/goat2-host-screen/src/direct_cdp/js/observe.js`: replaces `document.createTreeWalker` with a composed-tree walker entering open `el.shadowRoot`, expanding `<slot>.assignedNodes({ flatten: true })` (including slot fallback content and bare slotted text nodes), root-aware label lookup, `canvas` role emission, and expanded `computeStates`.
  - Verified Desktop `ObservationDraftBuilder.ts` + `serveReadPageOp` (`tab.read()`) across nested open Shadow DOM, `<slot>` light-DOM projection, and closed Shadow DOM.

### Review R1 Fixes (PR 2 — B6)
- Resolved 1 P0, 6 P1, 6 P2, and 1 P3 findings:
  - Direct CDP `Page.fileChooserOpened` confinement: captured `frameId` in `events.rs`, required main-session + main-frame match + `!pierce::is_sensitive_origin` in `ops_upload.rs`, added `FileChooserDisarmGuard` (`Drop` disarm on future cancellation), and refused non-file/non-button `<input>`/`<textarea>`/`<select>` before clicking.
  - Desktop `uploadViaFileChooserIntercept`: serialized per-tab interception via `chooserLockByTab`, armed/disarmed and dispatched mouse clicks on `sendMain` (wrapped in `runAsAgentInput`), enforced same-frame/session confinement, delivered main-frame uploads on `sendMain` (works before `observe()`) and OOPIF uploads on frame-bound `session.send`, and reported post-click failures as `unknown_after_effect` (latching `unknownEffect` and settling `unknown/lost_channel` in `AutomationActions.ts`).
  - Ledger accounting & input classification: added read-only `classifyEditableInput` before `setSpecializedInputValue` so non-specialized controls leave `requestId` free while specialized writes reserve/replay/settle in `ctx.ledger()` and latch `unknownEffect` on error; gated `\n`->`Enter` and `\t`->`Tab` translation to rich editors (`Enter` only on `<textarea>`, pure NFC `Input.insertText` on native `<input>`), and added `Input.imeSetComposition` to `agentInputOptionsForCdp`.
  - Coordinate & scale parity: emitted `scale = pixelWidth / effectiveCssWidth` in `direct_cdp/ops.rs` and `ScreenTabExtras.ts`, forwarded `cssWidth`/`cssHeight`/`dpr`/`pageScaleFactor`/`visualViewport` in `images.rs`, kept visual-viewport CSS coords (no `+ offsetX/Y`) for pointer dispatch (`toCssPoint` / `ops_input.rs`) and layout-viewport CSS coords (`+ offsetX/Y`) for `getBoundingClientRect()` hit-testing (`toLayoutCssPoint` / `ops_wait.rs`), and scaled screenshot-space `drag` `path` points in `ops_input.rs`.
  - Closed-shadow & slotted text hardening: inspected closed-shadow targets via `DOM.describeNode` before `set_value`/`upload`, used CDP `selectAll`/`deleteBackward` commands for `contenteditable` clearing, guarded `center_by_id.js` for `nodeType === 3`, computed `Range` bounds for bare slotted text in `observe.js`, checked `isVisible` before `<slot>` expansion, and restored `name` computation on shadow-hosting buttons/links/headings.
