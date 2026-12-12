# P13 Wave A: IME Enter guard burn-down (`ime-enter-guard-missing` 31 -> 0)

## Goal

Every Enter / NumpadEnter / keyCode 13 handler in DOM code (`apps/web`, `apps/desktop`, `packages/*`) ignores the
keydown that belongs to a Korean, Japanese or Chinese IME composition, so confirming a syllable never submits, renames,
searches, joins, comments or toggles a row. The `ime-enter-guard-missing` ceiling in `scripts/ratchets.json` drops
from 31 to 0 with `scripts/lib/ratchet-perf-safety.ts` unchanged.

## Baseline & Audit Evidence

- Baseline `origin/goat2` `c8b1815375` (2026-12-12). Class C2 (keyboard handlers across one app plus two desktop
  helpers; no contract, persisted state or permission change).
- Observed (`measureRepoRatchets` from `scripts/lib/ratchets.ts` on the baseline): 31 findings, 28 in `apps/web`, 3 in
  `apps/desktop`, none in `packages/*`.
- Inferred from reading the handlers, the 31 sites fall into four groups:
  - Text inputs that submit on Enter (real double-submit risk): bot chat tab rename (`bot-home/BotChatTabBar.tsx`),
    go to line (`components/files/FileGoToLine.tsx`), PDF find (`components/files/pdf/PdfFilePreview.tsx`), pull
    request search (`forge/V1PullRequestsToolbar.tsx`), SSH host and Pen join code (`fleet/addMachine/*`), Slack OAuth
    handoff code (`settings/ChannelCommonParts.tsx`), Slack settings fields (`settings/SlackSettingsPage.tsx`) and the
    Cmd/Ctrl+Enter diff comment shortcut (`components/diffs/commentSubmitShortcut.ts`).
  - Focusable rows, tabs and toggles (Enter or Space activates; a composing keydown can bubble from a nested input):
    18 sites in `AppearanceSettingsScreen`, `BotChatTabBar`, `NewBot`, `RightPanelEmptyState`, `RightPanelTab`,
    `PrWatchEventRow`, `TimelineMinimap`, `TimelineWorkEntryRow`, `TimelineWorkGroupRows`, `ToolCallCard`,
    `TurnMemoryDetails`, `WorkLog`, `FleetGraph` (2), `SidebarThreadRow`, `toast`, `FleetMachinesTable`,
    `V1ThreadPrChip`, `MediaGallery`.
  - Already guarded where the scanner cannot see it: `panelTabKeyAction` (`components/RightPanelTab.tsx`) is a pure
    helper whose only caller (`RightPanelTabs.tsx`) returns on `isImeComposingEvent` first; the guest preload annotation
    textarea (`apps/desktop/src/preview/guestPreload.cts`) calls its local `isComposingKeyEvent`, which P13-0 code
    review deliberately stopped accepting by name (devlog `2026-12-12-p13-0-frontend-lattice-dag-and-ratchets.md`).
  - Agent CDP key synthesis, no user keyboard event: `apps/desktop/src/preview/GuestDirectKeyInput.ts`
    (`planGuestKeyboardEvents`, from `Input.dispatchKeyEvent` params) and `apps/desktop/src/screen/ScreenTabRichInput.ts`
    (`dispatchRichTextSteps`, a newline in agent text becomes an Enter key step). Callers: `preview/Manager.ts`
    `dispatchDirectInput` and `screen/ScreenTabOps.ts` `type_text`.

## Decisions

- Web sites use the canonical `isImeComposingEvent` from `apps/web/src/ui-state/ime.ts`: an early return when the
  handler also acts on Escape, arrows or F2 (the IME owns those keys while composing), or a term in the Enter condition
  when Enter/Space is the only branch. The rename input keeps `stopPropagation()` before the guard so a composing
  Backspace never reaches the tab's close shortcut.
- `components/ui/toast.tsx` is web kit (L2) and already uses its 3 frozen kit -> shell import sites, so it checks
  `event.nativeEvent.isComposing || event.keyCode === 229` inline (the same check as `isImeComposingEvent` for a React
  keydown) instead of importing `ui-state/ime` (`pnpm check:frontend --changed origin/goat2` refused the import).
- `panelTabKeyAction` takes the keyboard event (`PanelTabKeyEvent = ImeKeyEventLike & { key }`) and owns its guard; the
  caller keeps its handler-wide guard because it also protects the M (mute) shortcut.
- `isCommentSubmitShortcut` widens its event type to `ImeKeyEventLike`; its only caller passes the React event.
- Guest preload: a sandboxed preload may only `require("electron")`, so the annotation textarea reads
  `event.isComposing` ahead of `isComposingKeyEvent` (which adds the page's composition window, keyCode 229 and
  Process/Dead keys); the comment says the read is there for the ratchet.
- Agent key synthesis: `planGuestKeyboardEvents` compares the Electron key code it sends (`keyCode === "Enter"`; only
  CDP key `Enter` maps to it), and `dispatchRichTextSteps` sends Enter and Tab from one per-key CDP event table
  (`RICH_TEXT_KEY_EVENTS`) in place of two duplicated branches. Both are behavior-preserving; the B6 test now pins the
  full CDP params and request ids of the four key events and passed before and after the refactor.
- The scanner (`scripts/lib/ratchet-perf-safety.ts`) is unchanged: no new guard names, no exemptions.
- GOAT 1 parity (read from the v1 checkout at `916b5ccc1b2`): v1 guards other Enter handlers the same way inline
  (`apps/web/src/components/CommandPalette.tsx:2546`, `apps/web/src/components/BranchPicker.tsx:180`); the v1 sources of the
  lifted files changed here, `commentSubmitShortcut.ts` and `panelTabKeyAction` (`RightPanelTab.tsx:277`) had no IME guard.
  `docs/PROVENANCE.md` records the adapted lifted files in a P13 Wave A section, following W7-3b.
- PR Evidence: no pixel changes, so the PR carries a Chromium capture of the bot chat tab rename under the same composing
  Enter keydowns on `origin/goat2` and on this branch, then a plain Enter (a throwaway browser test, not committed).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `p13a-ime-enter-guard-burn-down` ([#5525](https://github.com/goat-si/goat/pull/5525)) | P13 Wave A IME lane | 31 sites, ratchet 31 -> 0, tests | code reviewed at `7d7923ead0`; docs follow-ups after it; PR open, not merged (2026-12-12) |

## Verification Proofs

- RED on the baseline handlers: `apps/web` `vitest run --project unit src/ui-state/imeEnterGuards.test.tsx
  src/components/diffs/commentSubmitShortcut.test.ts` -> 6 failed, 1 passed (every IME case fired its action twice,
  once per IME shape; the comment shortcut returned true while composing).
- GREEN: the same files plus `RightPanelTabs.test.tsx` and `ui-state/ime.test.tsx` -> 4 files, 26 tests passed.
- Desktop: `node --test` on `BrowserFrontierB6.test.ts` (full key params pinned; passed before and after the table
  refactor), `GuestDirectKeyInput.test.ts` and `guestPreload.test.ts` (includes the IME Enter case in the annotation
  textarea) -> pass.
- `measureRepoRatchets` -> `ime-enter-guard-missing 0`.
- `pnpm --filter @goat2/web typecheck` -> exit 0; `apps/desktop` `tsc -p tsconfig.json` -> exit 0.
- `pnpm check:frontend --changed origin/goat2` -> ok, 0 new, 0 with more sites.
- `node scripts/check-discipline.ts` (range `origin/goat2...HEAD`) -> 0 findings.
- `vitest run --project unit --project unit-compiled --changed origin/goat2` -> 547 files: 536 passed; 11 files hit the 5 s
  timeout at load 13 and passed on an idle rerun (11 files, 103 tests). Browser `FleetMachinesTable` and
  `V1ThreadRightPanel` -> 18 passed.

## Review (on `7d7923ead0`)

- Codex `xai/grok-4.7` xhigh (local, read-only): PASS, no findings that block. Guards sit before the action on the same
  event; the rename input's `stopPropagation` and `WorkLogButton`'s delegated `onKeyDown` stay first; the desktop changes
  are behavior-preserving agent-input refactors; callers match the new types.
- Opus 5.5 through `aside exec` on mbp-hub (`gpt-6-luna` wrapper, read-only on the pushed branch): PASS, no P0/P1. One P2
  (check whether Base UI comboboxes suppress an IME Enter themselves) and P3 notes on scanner shape, test gaps and a stale
  comment. Only the wrapper's summary reached this thread (it cannot read the remote thread, and `continueFrom` cannot target
  a remote host), so the P3 text is not recorded here. The stale `RightPanelTab.tsx` seam header and its PROVENANCE row
  were fixed after the review.

## 2026-12-12: forward merge of `origin/goat2` `956f97f80e`

#5513 (P13-1) and #5528 (onboarding) landed and left the PR conflicting. Merged `origin/goat2` into the branch (no
rebase). The only textual conflict was the Pen join input in `apps/web/src/fleet/addMachine/AddMachinePenTab.tsx`: #5528
had added its own `e.nativeEvent.isComposing || e.keyCode === 229` guard to the same handler; the merge keeps one guard,
the canonical `isImeComposingEvent`. `scripts/ratchets.json` merged cleanly: it differs from `origin/goat2` only in
`ime-enter-guard-missing` (0), and #5513's ceilings (`mobile-unsafe-dynamic-imports` 1, `frontend-layer-allowlist` 1947)
stay. Proofs on the merge: `measureRepoRatchets` -> `ime-enter-guard-missing 0` (nothing that landed adds an unguarded
Enter handler); `pnpm check:ratchets` exit 0; `pnpm --filter @goat2/web typecheck` and desktop `tsc` exit 0;
`pnpm check:frontend --changed origin/goat2` ok; `node scripts/check-discipline.ts` 0 findings; focused web IME tests (with
`AddMachineDialog.test.tsx`) 5 files, 49 tests passed; desktop B6, `GuestDirectKeyInput`, `guestPreload` pass.

## Open Gaps

- P2 (Opus, fix forward): check whether Base UI combobox and menu inputs act on an IME Enter inside the library, outside
  the handlers this ratchet reads.
- Rendered tests cover 5 of the 31 handlers plus the two pure helpers; the others share the same guard and are held at 0
  by the ratchet.
- NOT RUN: a rendered test for the toast description trigger (its viewport needs the thread route); the guard is the
  inline form of the same check, and the scanner sees it.
