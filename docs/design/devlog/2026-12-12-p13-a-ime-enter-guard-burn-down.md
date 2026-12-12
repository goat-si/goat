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

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `p13a-ime-enter-guard-burn-down` | P13 Wave A IME lane | 31 sites, ratchet 31 -> 0, tests | pending push (2026-12-12) |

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

## Open Gaps

- NOT RUN: a rendered test for the toast description trigger (its viewport needs the thread route); the guard is the
  inline form of the same check, and the scanner sees it.
