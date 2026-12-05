# Lane goat2_pr_presentation_parity: pull requests outside the PR panel (GOAT 1 parity)

Owner 2026-12-05: "PR 표기 같은 게 GOAT 1보다 너무 별로야, UI 보고 제대로 가져와". Scope: every place a pull request shows
outside the right-panel PR detail panel (that panel is lane thr_a6bb457bc78844a4adc65f52d7e0610d's).
Refs: GOAT 1 `916b5ccc1b2` (v1), GOAT 2 `origin/goat2` `a431f966dc5`; host data from goat2_pr_card_state
(`ThreadCard.pullRequests`, branch head `bec49096d9c`, at Desk A when this was written).

## Plan (work phases)

- **S1+S2 rows on desktop and phone** (wp1): the GOAT 2 card shell (`seam/goat2/sidebar/cardShell.ts`) and the phone
  shell projection (`packages/v1/client-runtime/src/goat2/shellProjection.ts`) never set v1's `pullRequests`, so the
  lifted v1 sidebar row (badge, "+N", stack count, hover list, tooltip PR line, PR-number search, palette) and the
  phone's byte-identical row badge never showed a pull request. The mapping itself lands with goat2_pr_card_state's
  TS slice (`goat2_pr_card_state_s4`, which also projects watches); this lane stacks on it with the screen tests of
  what a person sees (`seam/goat2/sidebar/sidebarPullRequests.browser.test.tsx`,
  `apps/mobile/src/state/thread-pr-presentation.goat2.test.ts`) and one fix: a state this client does not know shows
  the number with "status pending" instead of a guessed green "Open".
- **S3 details card** (wp3): the ≡ card shows a GOAT 2-written chip (`forge/V1ThreadPrChip.tsx`) where GOAT 1 shows
  PR rows (state glyph, two-line title, number, checks glyph, "Show N more"; v1 `chat/ThreadDetailsThreadPrRows.tsx`).
- **S4 timeline / composer / bot home** (wp3): PR link hover preview stubbed (seam `pullRequest/PullRequestLinkPreview.tsx`),
  sent PR context chip returns null (seam `chat/UserMessageContextChips.tsx:40`), bot home lacks v1
  `goatBot/GoatBotPullRequestChips.tsx`.

## Gap ledger

(filled in as slices land)

