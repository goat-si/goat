# 2026-12-07 — Browser Redaction, Dialog Deadlock, HTML5 DnD, Verify & `discover()` Polish

- **Branch**: `goat2_neon_browser_redaction_dialog` (base `13216bdf7a`)
- **Lane**: Neon Hotfix Lane 1 (Browser Redaction + Dialog Deadlock + HTML5 DnD + Verify + `discover()` unwrap)

## Scope & Decisions

1. **`BD-216-R1` (Thread-wide permanent `redaction_refused` poisoning)**:
   - `apps/desktop/src/preview/automation/DeliverySession.ts`:
     - `admit()` skips forms already 100% covered before the current delivery (`covered.every((bit) => bit === 1)`), while global literal/encoded masking via `maskDynamic` stays active.
     - `cover()` returns `undefined` when zero new positions transition from `0` to `1`.
     - Tightened `SECRET_COOKIE_NAME` so non-HttpOnly `session-username` (and similar non-credential session metadata) does not bypass low-entropy preference filtering (`HttpOnly` cookies >= 12 chars remain unconditionally tracked).
   - `apps/desktop/src/preview/automation/AutomationActions.ts`: preserved `redaction_refused` / `redaction_history_lost` directly in `evaluate()` instead of converting them into `unknownAfterDispatch()`.

2. **Booking all-`[REDACTED]` & `BD-216-R2` (Cross-slot & Tail Cascade — B0 + B1)**:
   - `apps/desktop/src/preview/automation/Observation.ts` (strictly inside `maskAcrossSlots` L468–503 to avoid merge conflicts with Lane 2 `BD-201`):
     - **B0**: In `separator === ""` join, insert `" "` glue after any slot ending with a redaction marker (`[REDACTED]`, `••••••••`, `[redacted]`) and track exact slot start offsets using the same glue so `query-secret-param` (`[^&;#\t\n\f\r ]+`) cannot cascade across `[REDACTED]` into subsequent slots.
     - **B1**: Isolate disjoint changed spans via unique unchanged inter-marker anchors (failing closed to `[start, endJoined)` on ambiguity) so disjoint split secrets do not wipe innocent middle slots.
   - `apps/desktop/src/preview/automation/DeliverySession.ts`: break the same cascade across the stored `TAIL_CHARS` boundary when building `tailSlot` and updating `session.tail`.
   - `packages/secret-redaction/src/index.ts`, `crates/goat2-secret-redaction/src/lib.rs`, `packages/secret-redaction/fixtures.json`: skip re-matching exact `[REDACTED]` / `%5BREDACTED%5D` values in `query-secret-param` while continuing to redact `[REDACTED]<extra_tail>` (zero bypass).

3. **`BD-209-R1` (`confirm()`/`prompt()` 28s click deadlock)**:
   - `apps/desktop/src/preview/BrowserJavaScriptDialogs.ts`: insert into `openDialogs` / `recentAlerts` before firing `onDialogEvent`, and expose `waitForOpen(webContentsId)` returning `{ promise, cancel }`.
   - `apps/desktop/src/preview/TabLife.ts` + `apps/desktop/src/preview/Manager.ts`: wire `waitForDialogOpen(tabId)` onto `AutomationTabSource`.
   - `apps/desktop/src/preview/automation/AutomationLeaseHelpers.ts` + `AutomationPorts.ts` + `AutomationPort.ts`: race effecting CDP input sends against `waitForDialogOpen`, suppress late rejections after a dialog wins, and expose `port.pendingDialog(ref)` returning DeliverySession-masked open dialog state (failing closed to `[REDACTED]` on redaction refusal).
   - `apps/desktop/src/preview/automation/AutomationActions.ts` + `apps/desktop/src/screen/ScreenTabOps.ts` + `ScreenTabVerify.ts`: skip post-click/post-key DOM probes while a JS dialog is open and return redacted `pendingDialog` with `_verification: { verdict: "confirmed", evidence: ["observed:dialog_opened"] }` when newly opened.

4. **Targeted Browser Polish (`BT-E03a`, `BT-K08`, `BT-E05`, `BT-E06b`, `discover()`)**:
   - `BT-E03a`: `apps/desktop/src/preview/automation/AutomationLeaseHelpers.ts` + `AutomationPorts.ts` + `apps/desktop/src/screen/ScreenTabDrag.ts` + `ScreenTabOps.ts`: Playwright-style `Input.setInterceptDrags` + `Input.dragIntercepted` kept strictly inside desktop memory (stripping `files` and `text/uri-list`), switching to `dragEnter -> dragOver -> drop` with captured `DragData` when Chromium intercepts an HTML5 drag while preserving pointer drags (jQuery Sortable / Excalidraw) and `probeDraggable` fallback untouched.
   - `BT-K08`: `apps/desktop/src/screen/ScreenTabVerify.ts`: `type_text` confirms only on concrete `valueHash` or boolean `filled` change on `target` or the same `activeElement` (`!focusTargetChanged`), never from `undefined -> false`, focus drift, caret-only `selectionStart` movement with unchanged `valueHash`, or unrelated DOM/state/URL churn.
   - `BT-E05`: `apps/desktop/src/preview/automation/AutomationDomHelpers.ts` + `AutomationActions.ts` + `AutomationPort.ts` + `crates/goat2-host-screen/src/screen/tabs.rs`: distinguish synchronous `evaluate` page JS throws (`SyntaxError` -> `refused: evaluation_failed`, `nothingSent: true`; runtime throw -> `unknown: evaluation_failed`, `possibleCommit` preserved, no unknown-effect latch).
   - `BT-E06b`: accept `{ x, y }` targets cleanly in 2-arg `tab.drag({ x, y }, { x, y }, options)` (`crates/goat2-screen-cell/src/prelude.js`) and desktop `ScreenTabDrag.ts` (`parseDragTarget`).
   - `discover()` unwrap: `crates/goat2-screen-cell/src/prelude.js` unwraps `{ apps }` / `{ windows }` / `{ tabs }` / `{ items }` / array shapes in `screen.discover()` so `.map(...)` works on all three collections.

## Verification

- `pnpm --filter @goat2/desktop test`: **1049 passed, 0 failed, 1 skipped** (includes red-first tests in `DeliverySession.test.ts`, `ScreenTabInputFixes.test.ts`, `ScreenTabVerify.test.ts`, `ScreenTabEvaluate.test.ts`)
- `pnpm --filter @goat2/secret-redaction test`: **504 passed, 0 failed**
- `cargo test -p goat2-secret-redaction`: **7 passed, 0 failed**
- `cargo test -p goat2-screen-cell`: **146 passed, 0 failed**
- `cargo test -p goat2-host-screen --lib screen::tabs`: **47 passed, 0 failed**
- `cargo clippy -p goat2-secret-redaction -p goat2-screen-cell -p goat2-host-screen --all-targets -- -D warnings`: **pass (0 warnings)**
- `cargo fmt --check`: **pass**
- `pnpm -r typecheck`: **pass (all 43 workspace packages)**
- `pnpm check:ratchets`: **pass (all 19 ratchets green; `file-lines-over-1000` 15/15)**
- `.dSYM` check (`ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`): **0**
- `NOT RUN: live Electron Playwright e2e against external Booking.com / Saucedemo / Herokuapp (verified via unit/integration harnesses reproducing exact CDP & Electron -run-dialog protocols).`

## Round 1 P0/P1 Review Follow-up (2 P1s + 2 1-line P2 Hardenings)

- **P1 #1 (Runtime `SyntaxError` commit safety)**:
  - `apps/desktop/src/preview/automation/AutomationDomHelpers.ts`: require absence of runtime stack frames (`!hasRuntimeFrames`, checking `exceptionDetails.stackTrace.callFrames.length > 0 || stackTrace.parent !== undefined`) for `syntaxError: true`, so `submitOrder(); JSON.parse("{bad")` settles as `{ kind: "unknown", reason: "evaluation_failed" }` (`effectStarted: true`) while genuine compile-time `SyntaxError` (no stack trace) stays `refused` (`effectStarted: false`).
  - Red-first proof: `ScreenTabEvaluate.test.ts` failed before the fix (runtime `SyntaxError` with `stackTrace` returned `refused`), passed after.
- **P1 #2 (Post-`evaluate` redaction commit safety)**:
  - `apps/desktop/src/preview/automation/AutomationActions.ts` + `AutomationPort.ts`: settle post-execution `postRefresh` / `masked` `redaction_refused` and `redaction_history_lost` as `{ kind: "unknown", requestId, ref, at: ctx.now(), reason }`.
  - `crates/goat2-host-screen/src/screen/tabs.rs`: map `ScreenTabOutcome::Unknown` with `"redaction_refused"` / `"redaction_history_lost"` to `possibly_landed(reason, ..., refusal_step(reason))` (`may_have_landed = true`, `nothingSent = false`).
  - Red-first proof: `post_evaluate_unknown_preserves_evaluation_failed_and_redaction_codes_with_possible_commit` failed before the fix (`Unknown { reason: "redaction_refused" }` collapsed to `"unknown_outcome"`), passed after.
- **P2 1-line hardenings included**:
  - `apps/desktop/src/preview/automation/Observation.ts` (strictly inside `maskAcrossSlots`): added `jSlice.indexOf(seg) !== pos` uniqueness guard.
  - `apps/desktop/src/preview/automation/AutomationLeaseHelpers.ts`: strip MIME parameters via `mimeType.split(";")[0]?.trim().toLowerCase() === "text/uri-list"`.
- **Fresh Round 1 Verification**:
  - `node --test apps/desktop/src/screen/ScreenTabEvaluate.test.ts apps/desktop/src/screen/ScreenTabInputFixes.test.ts apps/desktop/src/preview/automation/DeliverySession.test.ts`: **34 passed, 0 failed**
  - `pnpm --filter @goat2/desktop test`: **1049 passed, 0 failed, 1 skipped**
  - `cargo test -p goat2-host-screen --lib screen::tabs`: **48 passed, 0 failed**
  - `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`: **pass (0 warnings)**
  - `cargo fmt --check`: **pass**
  - `pnpm -r typecheck`: **pass (all 43 workspace packages)**
  - `pnpm check:ratchets`: **pass (all 19 ratchets green; `file-lines-over-1000` 15/15)**
  - `.dSYM` count: **0**
