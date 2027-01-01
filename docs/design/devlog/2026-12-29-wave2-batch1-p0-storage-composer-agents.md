# Wave 2 Batch 1: Remote Storage Worktrees, Queued Edit Escape, AgentDetail Drafts, IME/Paste/ModelChip

## Goal
Deliver the R2-4 Wave 2 Batch 1 web fixes on top of `origin/goat2` (`fc119ed77b1`):
1. **P0 #1**: Prevent Settings › Storage from listing or deleting local worktrees when scoped to a remote machine, and show a localized remote-only notice.
2. **P0 #2**: Prevent `ThreadColumn` queued-message edit mode from becoming an inescapable one-way door when errors occur or the queued item dequeues; allow bare `Escape` to exit without stopping the running turn.
3. **P0 #3**: Keep `app_owned` `AgentDetail` mounted across child turn `runId` transitions and persist child drafts in `composerDraftStore`.
4. **P1 #5a/#6/#7**: Restore Korean/CJK IME `Cmd/Ctrl+Enter` + deferred Hangul flush, Finder `Cmd+V` non-media file attachment & workspace mention routing, and `ModelChip` keyboard open focus + single-`Escape` focus restoration.

## Baseline & Audit Evidence
- Baseline commit: `origin/goat2` `fc119ed77b1dd2e1319e658d8effe1eac89f81db` (observed via `git rev-parse HEAD` on 2026-12-29).
- Audit findings (reported by R2-4 audit, verified directly by code inspection and RED→GREEN regression tests):
  - `apps/web/src/settings/StorageSettingsPage.tsx:31-36` & `apps/web/src/StorageSettingsScreen.tsx:457-464`: `renderWorktreeSection` did not receive `isRemoteScope` and unconditionally mounted `<WorktreeTableSection />`.
  - `apps/web/src/threads/thread-mode/ThreadColumn.tsx:637-645,910-912`: shared ternary hid the Cancel button whenever `error` was set; `editing` never cleared on dequeue and bare `Escape` was unhandled.
  - `apps/web/src/agents/AgentsSurface.tsx:145` & `apps/web/src/agents/AgentDetail.tsx:542,553`: `AgentDetail` keyed on `[active.key, active.runId]` and stored drafts in ephemeral `useState('')`, unmounting and wiping drafts on turn completion.
  - `apps/web/src/composer/ComposerPromptEditor.tsx:314-322,625`: ProseMirror skips `handleKeyDown` while `view.composing`, swallowing Korean/CJK `Mod+Enter` and `Mod+S` stash; deferred Hangul was dropped on stash/blur and state-driven clears were skipped while composing.
  - `apps/web/src/composer/composerPasteDispatch.ts:233-249` & `apps/web/src/threads/thread-mode/ThreadColumn.tsx:979`: `isOnlyFileNames` only ran for image/media files (skipping Finder PDF/CSV/ZIP/code), and `onPasteFiles` bypassed `splitDroppedComposerFiles`.
  - `apps/web/src/providers/ModelChip.tsx:265-296,480-493`: keyboard open (`openRequestNonce`) left focus trapped in the composer behind the popup, and `Escape` dropped focus to `document.body`.

## Decisions
- **Defense-in-depth remote worktree guard**: Passed `isRemoteScope` into `StorageSettingsScreen.renderWorktreeSection`, rendered a localized `settings.storage.worktrees.remoteOnly` row across all 9 locales (with `hideTitle` to avoid duplicate `"Worktrees"` section headings), and added a `useSettingsMachineScope()` guard inside `V1WorktreeTableSection` so local inventory is never fetched under remote/loading/unavailable scopes.
- **Render-phase dequeue recovery & Escape isolation**: Auto-exited queued edit mode during render (zero new `useEffect` hooks), offering a localized recovery bar only when unsaved edits exist, and bound bare `Escape` via `useDocumentListener` guarded by IME, `escapeOwnedAbove`, and `paneRef` split-pane containment.
- **ProseMirror composing `handleDOMEvents.keydown`**: Handled composing `Mod+Enter` (including Linux/Windows `key: "Process"`, `code: "Enter" | "NumpadEnter"`) and `Mod+S` stash above ProseMirror's composing bailout, paired with `allowComposingSyncRef` so state-driven clears from stash/submit update the editor DOM cleanly.
- **ModelChip priority focus targeting**: Queried selected model row → first model row → rail button in strict priority order (avoiding DOM-order focus on the Favorites star button and its tooltip), excluded `document.body`/`document.documentElement` from saved focus targets, and verified single-`Escape` focus restoration in a live browser.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/0e91f488` | Wave 2 Batch 1 P0 fix lane | `apps/web/src/{StorageSettingsScreen,WorktreeTableSection,surfaces.screens.types}.ts*`, `settings/StorageSettingsPage.tsx`, `agents/{AgentsSurface,AgentDetail}.tsx`, `threads/thread-mode/ThreadColumn.tsx`, `composer/{ComposerPromptEditor,composerPasteDispatch}.ts*`, `providers/ModelChip.tsx`, 9-locale `settings.storage.json` + regression tests | `ce33b5fc87` (code, 2026-12-29, local unpushed) |

## Verification Proofs
All proofs run fresh on `ce33b5fc87` (observed now):
- **Targeted Vitest (unit + unit-compiled)**:
  - `pnpm --filter @goat2/web exec vitest run src/settings/StorageSettingsPage.test.tsx src/storageSettings.test.tsx src/agents/AgentDetail.composer.test.tsx src/composer/ComposerPromptEditor.test.tsx src/composer/ComposerImeAndPaste.test.tsx src/providers/ModelChip.keyboardFocus.test.tsx src/providers/ModelChip.test.tsx src/providers/ModelChip.deferred.test.tsx src/providers/ModelChip.resets.test.tsx src/threads/thread-mode/ThreadColumn.queuedEdit.test.tsx` → exit 0 (14 file runs, 113 tests passed).
  - Companion suites (19 file runs, 160 tests passed) → total 33 file runs, 273 tests, 0 failures.
- **Typecheck**: `pnpm -r typecheck` → exit 0 (all workspace packages including `apps/web`).
- **Surface parity**: `pnpm check:parity` → exit 0 (`surface parity: 0 finding(s)`, `client parity pairs: 81 pairs, 66 with shared golden vectors; 0 finding(s)`).
- **Ratchets**: `pnpm check:ratchets` → exit 0 (`file-lines-over-1000: 0/0`, `react-compiler-bailouts: 0/0`, `react-effect-hooks: 101/101`, `ime-enter-guard-missing: 0/0`, `recessed-precision-web-invariants: 0/0`, 9-locale web i18n: 0 problems).
- **Discipline check**: `node scripts/check-discipline.ts origin/goat2 HEAD` → run on final HEAD (0 findings).
- **Live browser visual & keyboard proof**: Captured Light & Dark PNGs of Settings › Storage and Thread composer + keyboard-opened ModelPicker via GOAT `screen.openTab` (`focusedModelRow: true`, single `Escape` → `panelClosed: true`, `activeRole: "textbox"`).
- **Independent Code C-Gate review** (`antigravity` / `gemini-4-neon` / `high`, `full-access`):
  - Round 1: `NEEDS_CHANGES` (2 P1s: composing `Mod+S`/`Mod+Enter` state-driven DOM clear; `ModelChip` `document.body` focus fallback; plus 4 P2s and 2 P3s). All fixed and regression-tested.
  - Round 2: `PASS` (0 P0, 0 P1, 0 P2; 1 non-blocking P3 Korean tone note).
- **Strict exclusion check**: `git diff --stat origin/goat2..HEAD -- crates/goat2-host-core/src` → `+0L`.
- `NOT RUN:` `cargo clippy -- -D warnings` / `cargo fmt --check` (zero Rust files modified, `+0L`; host environment lacks `kache` and `libssl-dev`).
- `NOT RUN:` `pnpm --filter @goat2/web test:browser` (Playwright Chromium headless shell binary is not installed on this host; live Chromium verification performed via GOAT `screen.openTab` instead).

## Open Gaps
- **P3 (fix-forward)**: Align `settings.storage.worktrees.remoteOnly` in `apps/web/src/i18n/translations/ko/settings.storage.json` from `합니다체` to `해요체` to match neighboring Korean storage strings.

## Follow-up: Train #8 Stage 2 `PR Web browser` Regression Fixes (2026-12-29)
Train #8 Stage 2 caught 4 browser test regressions in PR #7869 (`75b8d5654509`), traced to 2 root causes and fixed minimally with zero new test files:
1. **`AgentsSurface.browser.test.tsx > clears old detail immediately when the selected agent or its run changes`**:
   - Root cause: `AgentDetail.tsx` previously pinned `detailRunId = null` for all `app_owned` agents, ignoring replacement non-null `runId` transitions (`run-0` → `replacement-run`) and failing to clear stale detail synchronously inside `flushSync`.
   - Fix (`apps/web/src/agents/AgentDetail.tsx`): Track the last non-null `runId` per `agent.key` in render-phase state (`appDetailRun`) so turn completion (`runId -> null`) still avoids reloading or flashing (preserving P0 #3), while a distinct non-null `runId` updates `detailTarget` and resets `state` to `{ kind: 'loading' }` during render (clearing stale detail immediately on `flushSync`, aborting the prior `AbortSignal`, and reloading with the new `runId`). Regression added to existing `apps/web/src/agents/AgentDetail.composer.test.tsx`.
2. **`AnchoredPopup.browser.test.tsx` (3 failures: New Bot short-window light/dark `expected 175 to be -6`, field resize `expected 360 to be 186`)**:
   - Root cause: Adding `<div ref={attachModelPicker}>` around `<ModelPicker>` inside `<AnchoredPopup>` broke `popupPolish.css`'s direct-child selector `[data-goat2-popup-constrained] > [data-model-panel] { max-height: inherit; }` and `AnchoredPopup`'s direct-child `ResizeObserver`.
   - Fix (`apps/web/src/providers/ModelChip.tsx`): Removed the wrapper `<div>` completely so `<ModelPicker>` (`[data-model-panel]`) is once again the direct child of `<AnchoredPopup>` (`[data-model-chip-popup]`), moving keyboard-open focus handling onto the outer chip ref callback (`attachChipRoot`) targeting `popupRef.current` (zero new `useEffect` hooks). Direct-child assertion added to existing `apps/web/src/providers/ModelChip.keyboardFocus.test.tsx`.
- **Fresh verification after follow-up edits**:
  - Targeted Vitest (`unit` + `unit-compiled`, 18 file runs / 129 tests) + companion ModelChip suites (4 file runs / 8 tests) → **22 passed (22), 137 tests passed (137), 0 failed**.
  - `pnpm check:parity` → exit 0 (0 findings).
  - `pnpm check:ratchets` → exit 0 (ALL PASS; `react-compiler-bailouts: 0/0`, `file-lines-over-1000: 0/0`, `react-effect-hooks: 101/101`).
  - `pnpm -r typecheck` → exit 0.
  - `node scripts/check-discipline.ts origin/goat2 HEAD` → run on final commit (0 findings).
  - `crates/goat2-host-core/src` diff vs `origin/goat2` → `+0L`.

## Carry onto `origin/goat2` (`bccea66027`) (2027-01-01)
Carried PR #7869 cleanly onto `origin/goat2` (`bccea66027f51c224143ebcd2956177bbbbfa0f3`) on branch `carry/pr-7869-web-storage-queued-edit-ime` (`Supersedes #7869`):
- Resolved `apps/web/src/agents/AgentDetail.tsx` conflicts preserving both `secretDestination={childThreadTarget}` and `draftIdentity={...}`.
- Resolved `apps/web/src/composer/ComposerPromptEditor.tsx` conflict keeping `dropSecretShield(normalizeComposerSecretScope(prevIdentity, editorInstanceId))` alongside `deferredImeUpdateRef.current = false`.
- Adapted `apps/web/src/settings/StorageSettingsPage.test.tsx` remote-scope test to `createTestDom()` (`#7943`).
- Extracted cohesive helper modules (`settings/StorageWorktreesSection.tsx`, `agents/agentDetailDraftState.ts`, `composer/composerImeKeys.ts`, `providers/modelChipFocus.ts`, `threads/thread-mode/queuedEditController.tsx`) and lazy-loaded rare-path `QueuedEditStatusBars.tsx` + `WorktreeHandoffResult` (splitting `threads/worktreeHandoffFeedback.ts`) so all touched production files and functions satisfy `orca-per-path-no-growth`, `orca-function-budget`, `react-compiler-bailouts: 0/0`, `ThreadColumn.tsx` <= 1000L, and `first-frame JS (bots with a split thread)` stays within the `2,479,000 B` gzip budget without raising any ceiling.
- Verification on carried head:
  - Targeted Vitest (`unit` + `unit-compiled`): 19 file runs / 162 tests passed, 0 failures.
  - `pnpm -r typecheck` → exit 0.
  - `pnpm check:i18n` → exit 0 (9 languages, 17454 keys, 0 missing keys, 0 problems).
  - `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs` → exit 0 (`entry bundle check passed`).
  - `pnpm check:ratchets` → exit 0 (ALL PASS).
  - `pnpm check:parity` → exit 0 (`surface parity: 0 finding(s)`, `client parity pairs: 81 pairs, 0 finding(s)`).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` → exit 0 (`0 finding(s)`, zero waivers).
  - `node apps/web/scripts/check-web-flat.mjs` → 0 findings on touched/added files (2 pre-existing untouched `apps/web/src/preview-sessions/{FinalScreenshotCard,PreviewCardHeader}.tsx` findings on `origin/goat2` `bccea66027`).
  - `NOT RUN:` `cargo clippy -- -D warnings` / `cargo fmt --check` (Rust untouched, `+0L`; host lacks `kache`/`libssl-dev`); `pnpm --filter @goat2/web test:browser` (Playwright headless shell not installed on host; live UI verified via GOAT `screen.openTab`).

## PR #8289 follow-up, 2027-01-01

On `5512eb1b2c`, `apps/web/src/composer/ComposerPromptEditor.tsx:473-477` deferred non-empty IME changes.
The dequeue path in `apps/web/src/threads/thread-mode/queuedEditController.tsx:83-85` read the last React value before
`ThreadColumn.tsx:942` switched drafts. GOAT 1 at `916b5ccc1b2:apps/web/src/components/chat/useQueuedRunEdit.ts:327-338`
recovers from a separate draft store. Here the editor owns the pending text until composition ends.

On same-thread dequeue, read pending IME text from the editor before clearing the edit. Otherwise retain the
controlled draft so editor normalization alone cannot trigger recovery. Keep the existing Restore action and layout.

- Red on `5512eb1b2c` with the new regression in `queuedEditController.test.tsx`. The textbox showed
  `안녕하세요` but the Restore button was absent after dequeue.
- The first implementation passed all 40 tests across the unit and unit-compiled projects, but a render-time
  ref argument caused a React Compiler bailout. Passing the editor ref into the hook instead yielded
  `0 bailout(s) in 3 file(s)` from `node scripts/react-compiler-bailouts.ts` on the editor, controller and column.
