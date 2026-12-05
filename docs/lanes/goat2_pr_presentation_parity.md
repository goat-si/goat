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


| # | Surface | GOAT 1 @916b5ccc1b2 (what a person sees) | GOAT 2 before this lane | Worse in GOAT 2 | Verdict |
|---|---|---|---|---|---|
| 1 | Desktop sidebar row PR badge | \`components/sidebar/SidebarThreadRow.tsx:568-580,940-955\`, \`ThreadStatusIndicators.tsx:164-330\`: state glyph + number in the state tone (open green, draft grey, merged violet, closed red); "+N" for several; stack count; hover lists every PR with glyph, number, title, "+N more in Linked items" (shot \`v1-sidebar-stack-popover.png\`, \`v1-sidebar-hover-multi.png\`) | \`seam/goat2/sidebar/cardShell.ts\` never set v1 \`pullRequests\`: no badge at all (shot \`s1-sidebar-before.png\`) | missing entirely | **fixed**: mapping in goat2_pr_card_state_s4 + this lane's S1 (screen test, unknown state honest); after: \`s1-sidebar-after.png\`, \`s1-sidebar-popover-after.png\` |
| 2 | Row hover tooltip PR line | \`SidebarThreadRow.tsx:192-196\` (\`ThreadPullRequestsMiniList\` in the row tooltip; shot \`v1-sidebar-hover-merged.png\`) | empty (same cause) | missing | **fixed** (same data; lifted tooltip) |
| 3 | Sidebar search and palette by PR number | \`Sidebar.logic.ts\` \`threadPullRequestSearchTerms\`, \`CommandPaletteThreadItems.tsx\` | no PR terms (same cause) | missing | **fixed** (same data; lifted code) |
| 4 | Phone thread row PR badge | \`apps/mobile/.../thread-list-v2-items.tsx:1014-1051\`, \`state/thread-pr-presentation.ts\`: number, tone, "+N", spoken "#41 pull request open" | \`packages/v1/client-runtime/src/goat2/shellProjection.ts\` set no \`pullRequests\`: no badge | missing | **fixed**: s4 mapping + S1 phone test (\`apps/mobile/src/state/thread-pr-presentation.goat2.test.ts\`) |
| 5 | PR state the client does not know | v1 shows the number with "status pending" when there is no snapshot (\`ThreadStatusIndicators.tsx:186\`) | s4 mapped any unknown state to "open" (green) | a guess shown as fact | **fixed** in S1 (snapshot null on web and phone). Aggregate of unknown + merged still reads "overall open", as GOAT 1 does (\`threadPullRequests.ts:295-302\`) |
| 6 | Composer context strip PR badge (started thread) | \`BranchToolbarBranchSelector.tsx:917-928\` (toolbar mode, beside the branch picker), mounted for server threads \`ChatView.tsx:1847-1862,3929-3977\` | started threads mount no context strip (\`threads/ThreadMode.tsx:1910\` mounts \`NewThreadToolbar\` for drafts only) | missing | **dropped (owner 2026-12-05)**: GOAT 1 shows this strip for started threads only with the setting \`persistComposerContextStrip\`, default off (\`BranchToolbar.logic.ts:86-99\`, \`settings.ts:371-373\`), so it was not what people saw |
| 7 | Thread details card (≡) PR rows | \`chat/ThreadDetailsThreadPrRows.tsx:31,69\`, \`ThreadDetailsPrRows.tsx\`, \`ThreadDetailsPrRow.tsx\` (567 lines): state glyph, two-line "title", "#312" + checks glyph, watch eye, merge/ready/fix-checks actions, "Show N more" (shot \`v1-thread-composer-focus.png\`, right card) | \`seam/goat2/forge/V1ThreadPrChip.tsx\` (GOAT 2-written): one "#N · +k" chip with a worst-state dot and a switcher popover | different look, no titles in place, no actions | **fixed** S6 \`dd8b9f6ca2c\` (owner 2026-12-05: GOAT 1 shape; right-panel lane handed the card over): GOAT 1 rows, read-only; Merge/Ready/Fix wait for cc-07's writes. Fix forward: passed/total shows only once the detail is read |
| 8 | Rail / account "Pull requests" list rows | \`pullRequest/PullRequestRow.tsx:117-215\`: glyph, "#N title", checks popover, review glyph, stack popover, change breakdown, context menu on the number, hover-intent prefetch | \`seam/goat2/forge/V1PullRequestsRow.tsx:150-198\` (adapted): glyph, number, title, checks and review glyphs, diff stat, author, branches, time (shot \`audit-pulls-list.png\`) | no checks/stack/breakdown popovers, no "open on host" context menu, no hover prefetch | **open, minor** (popovers read PR detail methods from cc-07) |
| 9 | Timeline PR link hover preview | \`ChatMarkdown.tsx:1147\`, \`pullRequest/PullRequestLinkPreview.tsx:39\` | seam \`pullRequest/PullRequestLinkPreview.tsx:1-10\` renders the plain link | no preview card | **fixed** S5 \`a5203caeb38\`: GOAT 1's card from the shared summary. Fix forward: remote-machine links read locally; \`#N\` reference links do not confirm-and-open the PR panel; no "opened" time and no comment/commit subject until cc-07's reads |
| 10 | Sent message PR context chip | \`chat/UserMessageContextChips.tsx:138-154,509-525\` | seam \`chat/UserMessageContextChips.tsx:40\` returns null for non-review kinds | chip missing | **open** (next slice) |
| 11 | Bot home task rows PR chips | \`goatBot/GoatBotHomeWork.tsx:574\`, \`GoatBotPullRequestChips.tsx\` (up to 2 chips, glyph + "#N" + state word, "+N more") | \`bot-home/BotOverviewTasks.tsx\` shows title and status only | missing | **fixed** S3 \`ae0d8849b38\`: lifted chips under each task's status line, spoken row name carries them; shows once \`ThreadCard.pullRequests\` lands |
| 12 | Inbox / notification PR items | not verified at the pin | seam \`inbox/feed.ts:25-44\` builds pending requests only | unknown | **NOT VERIFIED** |
| 13 | Remote-machine thread | same row badge | the card mapping keys by the card's machine; remote cards carry \`pullRequests\` through the peer panel (s2b) | none expected | **NOT RUN** (no remote fixture) |

Screenshots (local, not in the repo: they show real thread titles): GOAT 1 from the live v1 server on this Mac,
\`~/.cache/goat2/scratch/pr_presentation/v1/\`; GOAT 2 from screen tests over the fake host, \`.../v2/\`.
GOAT 1's Pull requests page stayed on "Loading" under a read-only pairing, so row 8 compares by source.

Host data: \`ThreadCard.pullRequests\` (goat2_pr_card_state) carries state, draft, checks, review decision,
mergeability, watch; it carries no link source and no stack, so GOAT 2 cannot show v1's stack count or hide
stack-dismissed links yet (listed for goat2_pr_card_state).
