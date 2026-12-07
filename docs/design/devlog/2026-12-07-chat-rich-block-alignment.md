# Chat rich block alignment

## Goal
In the desktop chat, Markdown tables, live-html visuals, chart-json charts, html-render pages and Mermaid diagrams start
on the prose column's left edge at every width. Short tables fill the column and stop there; a table wider than the
column scrolls inside its own frame (which may use the right gutter in a thread); visuals keep the column width. The
Appearance > Chat width setting stays the reader's lever for more room.

## Baseline & Audit Evidence
- Baseline: origin/goat2 at 53d7ff0c722 (2026-12-07).
- Reported (owner, 2026-12-07): a Markdown table much wider than the ~52rem prose column, breaking out on both sides.
- Inferred from code: 56e8b43092c added a symmetric breakout in apps/web/src/v1/seam/v1-entry.css (every table,
  live-html, chart-json, goat-viz, Mermaid and html-render block got width max(100%, min(--chat-rich-max-width, ...))
  with negative margin-inline) and a matching bot-visual breakout in apps/web/src/bot-home/botChatPolish.css.
- Observed (e2e on base, scene v1-rich-blocks, sidebar and side panels closed): at 1440 px the thread table starts
  87.5 px left of the paragraph; in bot chat a 3-row table is 1218 px wide against an 833 px column. At 900 px panes are
  at most 56rem, so the old rule already collapsed there.
- Observed (real thread view): ChatCanvas keeps --chat-lane-inset-end (276 px) for the details card even when it is
  closed, so at 1440 px with the sidebar open the lane already fills its pane and neither the breakout nor the wide
  setting has room. The owner's case needs spare pane width (sidebar collapsed or a wider window).
- GOAT 1 (v1 apps/web/src/v1/index.css .chat-markdown table): width: 100% inside a ScrollArea, cells capped at 24rem
  (GOAT 2 seam: 22rem with a 4.5rem floor); a table fits its column and wraps cells to their floor before scrolling.
- References studied by the coordinator: Codex desktop .TableFrame/.TableViewport (frame in the gutters, start gutter
  padded back, min-width = column, overflow-x: auto); Antigravity (diagrams and charts exactly at column width).

## Decisions
- One alignment axis; no symmetric breakout anywhere (coordinator).
- Tables in GOAT 2 timelines: width max-content, min-width 100% (columns size to content, never narrower than the
  column). In thread timelines the frame (.chat-markdown-table-container) is max-content with max-width
  max(100%, (100% + min(--chat-rich-max-width, pane room)) / 2): it can reach at most half the spare pane width into the
  right gutter, the room the centred lane leaves on its right, so its left edge never moves. Bot replies, full chat
  width, the right panel and panes at most 56rem keep the frame at the column. The rule's conditions sit in :where() so
  those overrides win (the first version lost to them; caught by the right-panel harness test).
- GOAT 2 keeps v1's bordered frame on the scroll area root, so the Codex start-gutter padding is not needed: the frame
  itself starts on the prose edge and the first column stays there at scroll 0.
- Mermaid: the diagram has no frame, so it starts on the prose edge (CSS override of v1 MermaidDiagram.tsx's
  justify-center, scoped to GOAT 2 timelines; the lifted file is unchanged).
- botChatPolish.css: both 56e8b43092c blocks removed (the reset and the bot-visual breakout).

## Branch & Commits
- Branch goat2_chat_rich_block_alignment (base 53d7ff0c722). Head SHA in the READY report.

## Verification
- e2e apps/web/e2e/chat-rich-block-alignment.spec.ts (new fake scenes v1-rich-blocks and v1-rich-blocks-bot): base
  6 failed / 4 passed; branch 10 passed (thread and bot chat, 1440 and 900 px, light and dark, wide and full).
- Browser: apps/web/src/v1/seam/goat2/chatRichBlockAlignment.browser.test.tsx (replaces chatWideBreakout) plus
  MarkdownTableLayout, bot-home and timeline browser tests: 15 files, 45 tests passed.
- Gates: pnpm -r typecheck exit 0; pnpm check:ratchets exit 0; v1-lift --check 0 problems; check-discipline 0 findings.
- Design lint (cxc-dev-design ui-lint.mjs): static on the changed CSS and test, 0 findings; --render on the scene at 390
  and 1280 px, WARN only (axis labels under 12px, 5 overlapping text boxes), the same counts as base.
- Light review (Codex gpt-6.1-terra xhigh, one round): PASS, no P0/P1. Its two P2 test gaps were fixed forward: the
  thread scene now requires the html-render block, and at 1440 px the thread's 12-column table frame must reach into the
  right gutter and be painted there.
- Pre-existing, unrelated: e2e/htmlrender.spec.ts fails the same way on clean base (the sandboxed frame never shows its
  page); bot-home-narrow and bot-home-korean pass.
- NOT RUN: mobile web view on a phone-sized device (apps/mobile is native; the web view shares these rules, and the 390 px
  render lint showed no horizontal overflow). NOT RUN: Windows/macOS packaged app (CSS only).
