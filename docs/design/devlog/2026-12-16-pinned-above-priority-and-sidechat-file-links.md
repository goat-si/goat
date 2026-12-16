# 2026-12-16 — Pinned Above Priority & Side Chat File Hyperlink New Tab

- **Base:** `origin/goat2` (`ab65a85801c`)
- **Branch:** `goat2_fix_pinned_and_sidechat_file_links`
- **Areas:** `apps/web/src/sidebar/`, `apps/web/src/components/ChatMarkdown.tsx`, `apps/web/src/components/chat/`, `apps/web/src/timeline/`, `apps/web/src/threads/thread-mode/`

## Root Causes

1. **Pinned threads stayed in Priority instead of moving up to Pinned:**
   - The Activity sidebar (`ThreadSidebarList.tsx`, `ThreadSidebarVirtualList.tsx`) renders the `Pinned` section above `Priority (N)`.
   - However, `placeRoot()` in `apps/web/src/sidebar/sidebarPartitionCache.ts` delegated directly to `resolveThreadListSection`, where `priority` takes precedence over `pinned`. Any pinned thread that was running, unread, needed attention, or had an unread launched child stayed below the `Pinned` header inside `Priority` (and could not be drag-reordered among pinned rows).
2. **File hyperlinks clicked inside Side Chat did nothing:**
   - `ThreadMode.tsx` mounts `<V1ThreadRightPanel>` under the main thread's key, while Side Chat renders `<ThreadColumn card={sideCard} sideChatOf={selected} />`.
   - `ThreadColumn.tsx` passed the side chat's own `threadId` to `V1ThreadTimeline`, so `ChatMarkdown` invoked `useRightPanelStore.getState().openFile(sideThreadRef, ...)` against an unmounted right-panel bucket keyed by the side chat ID instead of the parent thread's mounted Right Panel.

## Fixes

- **Pinned stays in `Pinned` (`apps/web/src/sidebar/sidebarPartitionCache.ts`):**
  - In `placeRoot()`, non-snoozed pinned threads now always resolve to `section = "pinned"` (snooze still wins until its wake boundary).
  - Priority's post-read hold does not apply to pinned threads (they keep only their live `lifted` rank in `rankOf` / `urgentKeys` so status indicators stay accurate and incremental delta passes match full rebuilds identically).
- **Side Chat file links open a new Right Panel tab (`ChatMarkdown.tsx`, `timelineRowContext.ts`, `MessagesTimeline.tsx`, `Timeline*Rows.tsx`, `ProposedPlanCard.tsx`, `V1ThreadTimeline.tsx`, `surfaces.types.ts`, `ThreadColumn.tsx`):**
  - Added optional `panelThreadId` / `panelThreadKey` / `panelThreadRef` (defaulting automatically to `card.sideChatOf` when omitted, and preserving `threadRef` for side-chat-local media/attachments/scroll/memory identity).
  - Routed all Right Panel surface actions (`openFile`, code-block `openFile`, audio `openFile`, skill `$chip` open, PR links, browser preview links, and turn/tool diffs) to `panelThreadRef` so clicking any file hyperlink in Side Chat opens a new File tab beside the Side Chat tab in the parent thread's Right Panel.
  - Added `effectiveThreadCwd(sideChatOf)` fallback for Side Chat `cwd`.
- **First-frame entry bundle budget fix (`apps/web/src/sidebar/deferredGroupedViews.ts`, `ThreadSidebarList.tsx`, `FilePreviewPanel.tsx`):**
  - `20261216.2` `ci:full` (`49758101683`) failed `Fast TypeScript checks` with `first-frame JS (threads with a terminal drawer)` at `2,960,013 B gzip` (13 B over `2,960,000 B`).
  - Lazy-loaded the optional `Status` / `Flat` / `Archived` sidebar views via `deferredSurface` (`deferredGroupedViews.ts`) and lazy-loaded `ReadOnlySourcePreview` in `FilePreviewPanel.tsx` (eliminating Vite's `[INEFFECTIVE_DYNAMIC_IMPORT]` warning), bringing `threads with a terminal drawer` down to `2,955,075 B gzip` (`-5.5 KB`, `entry bundle check passed`).

## Verification

- `apps/web/src/sidebar/sidebarPartitionCache.test.ts` (11 tests, including full vs incremental parity and Pinned-above-Priority + unpin + snooze regression).
- `apps/web/src/sideChat/sideChatFileLink.test.tsx` (3 tests: local `file:///` link, automatic `card.sideChatOf` fallback on remote Side Chat, external absolute `file:///` link).
- `apps/web/src/sidebar/pinnedAndSideChatFileLink.browser.test.tsx` (Chromium Light & Dark full `<ThreadMode>` E2E verifying both fixes and capturing screenshots).
- Local web gates: `oxlint`, `check:i18n`, `check:ratchets`, `check-discipline`, `check:parity`, `@goat2/web typecheck`.
- `NOT RUN:` full workspace vitest suite and opt-in `ci:web` label (owner directive: Fast CI only; full suite runs in release `ci:full`).
