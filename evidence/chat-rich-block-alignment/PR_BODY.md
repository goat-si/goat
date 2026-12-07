## Summary

In the desktop chat a Markdown table (and every live-html visual, chart, html-render page and Mermaid diagram) was wider than the prose column around it and stuck out on both sides. 56e8b43092c gave all of them a symmetric breakout up to `--chat-rich-max-width`, whether or not their content needed the room. Now every rich block starts on the paragraph's left edge at every width:

- **Tables** follow the Codex desktop model. Columns size to their content (cells still cap at 22rem and wrap past it) and a table is never narrower than the column, so a short table fills the column and stops there. A table wider than the column scrolls horizontally inside its frame. In a thread the frame may reach into the right gutter, by at most half the pane's spare width, so its left edge and first column stay on the prose edge. Bot replies, the **full** chat width, the right panel and panes at most 56rem keep the frame at the column.
- **Charts, live-html, goat-viz, html-render pages and Mermaid** take the column width (the Antigravity model). A Mermaid diagram has no frame, so the drawing itself now starts on the prose edge; wide diagrams still scale down or scroll and keep their expand action.
- **Bot chat** (`botChatPolish.css`) drops its own visual breakout. Its cards stay at the column.
- **Appearance > Chat width** (comfortable / wide / full) still widens the column, and every block widens with it.

GOAT 1 (v1 `apps/web/src/v1/index.css` `.chat-markdown table`, ~L2602-2611) sized every table to `width: 100%` and wrapped cells down to their floor before scrolling. That is what squeezed the 12-column table's Notes column into five lines in the "before" shot. GOAT 2 keeps v1's frame, cell caps, Korean floor and scroll area, and changes only the sizing.

Not visible on base at 1440px with the sidebar open: the real thread canvas keeps 276px for the details card on the right (`--chat-lane-inset-end`, even with the card closed), so the lane already fills the pane. The owner's case appears once the pane has spare width, which is why the new scenes start with the sidebar collapsed.

## Before / after

Thread view, scene `v1-rich-blocks` (sidebar collapsed):

| | Before (origin/goat2) | After |
|---|---|---|
| 1440 light | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/before/v1-rich-blocks-1440-light.png?raw=true" alt="before 1440 light" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-1440-light.png?raw=true" alt="after 1440 light" width="420"> |
| 1440 dark | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/before/v1-rich-blocks-1440-dark.png?raw=true" alt="before 1440 dark" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-1440-dark.png?raw=true" alt="after 1440 dark" width="420"> |
| 900 light | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/before/v1-rich-blocks-900-light.png?raw=true" alt="before 900 light" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-900-light.png?raw=true" alt="after 900 light" width="420"> |
| 900 dark | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/before/v1-rich-blocks-900-dark.png?raw=true" alt="before 900 dark" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-900-dark.png?raw=true" alt="after 900 dark" width="420"> |

Bot chat, scene `v1-rich-blocks-bot`:

| | Before (origin/goat2) | After |
|---|---|---|
| 1440 light | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/before/v1-rich-blocks-bot-1440-light.png?raw=true" alt="before 1440 light" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-bot-1440-light.png?raw=true" alt="after 1440 light" width="420"> |
| 1440 dark | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/before/v1-rich-blocks-bot-1440-dark.png?raw=true" alt="before 1440 dark" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-bot-1440-dark.png?raw=true" alt="after 1440 dark" width="420"> |
| 900 light | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/before/v1-rich-blocks-bot-900-light.png?raw=true" alt="before 900 light" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-bot-900-light.png?raw=true" alt="after 900 light" width="420"> |
| 900 dark | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/before/v1-rich-blocks-bot-900-dark.png?raw=true" alt="before 900 dark" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-bot-900-dark.png?raw=true" alt="after 900 dark" width="420"> |

After only: visuals (live-html, Mermaid) and the chat width setting:

| | Thread | Bot chat |
|---|---|---|
| 1440 light, visuals | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-1440-light-visuals.png?raw=true" alt="thread visuals light" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-bot-1440-light-visuals.png?raw=true" alt="bot visuals light" width="420"> |
| 1440 dark, visuals | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-1440-dark-visuals.png?raw=true" alt="thread visuals dark" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-bot-1440-dark-visuals.png?raw=true" alt="bot visuals dark" width="420"> |
| Chat width: wide | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-1440-wide.png?raw=true" alt="thread wide" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-bot-1440-wide.png?raw=true" alt="bot wide" width="420"> |
| Chat width: full | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-1440-full.png?raw=true" alt="thread full" width="420"> | <img src="https://github.com/goat-si/goat/blob/goat2_chat_rich_block_alignment_evidence/evidence/chat-rich-block-alignment/after/v1-rich-blocks-bot-1440-full.png?raw=true" alt="bot full" width="420"> |

## Verification

- `pnpm exec playwright test e2e/chat-rich-block-alignment.spec.ts` (new; real thread view and bot chat on new fake scenes `v1-rich-blocks` / `v1-rich-blocks-bot`). It checks, within 1px, that every table frame, chart, live-html, Mermaid diagram and html-render page starts on the paragraph's left edge; that a short table equals the column; that the 12-column table scrolls inside its frame with no sideways overflow on the timeline or page; that at 1440px the thread's wide-table frame reaches into the right gutter and is painted there; and that the wide and full chat widths widen the column and the blocks together. It runs at 1440 and 900px in light and dark. **origin/goat2: 6 failed / 4 passed** (thread table 87.5px left of the paragraph; bot short table 1218px in an 833px column). **This branch: 10 passed.**
- `pnpm exec vitest run --project browser` on `chatRichBlockAlignment.browser.test.tsx` (replaces `chatWideBreakout.browser.test.tsx`; keeps the 52rem lane, 640px, right-panel, user-bubble and bot wide/full cases), `MarkdownTableLayout.browser.test.tsx`, `src/bot-home` and `src/v1/seam/goat2/timeline`: 15 files, 45 tests passed. The right-panel case caught a specificity bug in the first version, fixed with `:where()`.
- `pnpm exec vitest run --project unit src/host src/scenes`: 76 files, 483 tests passed.
- e2e `bot-home-narrow.spec.ts`, `bot-home-korean.spec.ts`: passed. `htmlrender.spec.ts` fails identically on clean origin/goat2 (the sandboxed frame never shows its page); it predates this PR.
- `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: exit 0 (non-null assertions 320/320). `GOAT_V1_LIFT_SOURCE=<repo> python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2`: 0 findings.
- Design lint (`cxc-dev-design` `ui-lint.mjs`): static on the changed CSS and test, 0 findings. `--render` on `/?fake=v1-rich-blocks` at 390 and 1280px: WARN only (chart axis text under 12px; 5 overlapping text boxes), the same findings and counts as origin/goat2, and no horizontal overflow.
- Light review (Codex gpt-6.1-terra xhigh, one round): PASS, no P0/P1. Its two P2 test gaps were fixed in 083f284dd.
- NOT RUN: `apps/mobile` native app (untouched; the mobile web view shares these rules, and the 390px render lint shows no horizontal overflow). NOT RUN: packaged desktop app on macOS/Windows (CSS and test-fixture change only).

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed (`DESIGN.md` §9, `docs/design/devlog/2026-12-07-chat-rich-block-alignment.md`).
- [x] Security-sensitive changes: none.
- [x] Contributor attribution: not applicable.
