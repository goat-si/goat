# Board C06-Web: tree-native thread board UI for desktop and web

## Goal
A person working in a thread can open that thread's board from the header and see, in one calm view, the goal, what
needs them, the outcomes, the members (with Quick steer and live work controls) and the activity, without losing the
thread underneath (composer draft, scroll, canvas). A thread moved under a new parent (#6059) is offered, never forced,
a place on that parent's board. A Bot Inspector task handed off on the bot's board shows its handoff detail. Desktop and
web share the same code; mobile is Cycle 07.

## Baseline & Audit Evidence
- Branched from #6097's head \`3c08dc98cf\` (\`board_ws/1\`: \`subscribe_board\`, \`board_action\`, \`HostClient.subscribeBoard\`,
  \`HostClient.boardAction\`), later \`f4c84a1a6e\`; #6097 squash-merged into \`goat2\`, so the branch merged \`origin/goat2\`
  \`9676676b14\` once (\`e248a3ccff\`) and targets \`goat2\`.
- Observed: \`host_status.boardWs\` is not a \`HostCapabilityField\` in \`@goat2/client\`; the web client reads it through
  \`watchHostStatus\` (\`apps/web/src/board/lazy.ts\`), so no package changes.
- Observed: \`join_thread\` is \`{action: "join_thread", boardId, threadId}\` (no \`input\` wrapper;
  \`packages/contracts-rs/src/generated/BoardWsAction.ts\`). Boards of threads on another machine are not routed
  (#6097 devlog, open gap 3), so the entry is offered for local threads only.
- Observed at the old base \`3c08dc98cf\`: threads first frame 2,922,626 / 2,934,000 B gzip and "threads with a terminal
  drawer" 2,959,512 / 2,960,000 B (488 B headroom; that ceiling may not be raised: check-entry-bundle.mjs comment);
  bot-inspector feature chunk 22,964 / 26,000 B.
- Observed: \`react-effect-hooks\` and \`react-effect-hooks-justified\` are frozen; \`manual-memo-hooks\` is 0; the
  frontend lattice (\`scripts/check-frontend-layers.py\`) lets \`src/features/<name>/\` import only packages and the kit.

## Decisions
- Layout follows the lattice (lead): the pure data layer lives in \`apps/web/src/features/board/\` (\`boardModel.ts\`,
  \`boardSource.ts\`, \`boardState.ts\`, \`useBoard.ts\`, \`useBoardAttention.ts\`, \`boardClient.ts\`, barrel \`index.ts\`);
  the UI (it needs i18n, icons, tooltips, IME helpers, all shell) lives in \`apps/web/src/board/\`, like
  \`features/orchestration\` + \`src/orchestration\`. The brief placed components under \`features/board/\`; that adds 12
  frontend-layer violations the allowlist may not take.
- One shared store per board scope (client instance = account generation, environment, machine, board id; an epoch
  change resyncs). The first subscriber subscribes before the first read (no gap), then reads \`limit: 50\`, members
  \`includeInactive: false\` and \`plan_read\`. A reconnect resubscribes with \`{afterSeq, epoch}\` and reads pages of 200
  while \`more\`. \`resync\`, \`cursor_expired\`, \`epoch_mismatch\` and \`cursor_ahead\` start over (at most 3 in a row).
  Read with \`useSyncExternalStore\`; no effect hooks were added.
- The resume cursor is a store-level recovered seq moved only by read pages and the subscription's own stream, never by
  a post's answer or the newest event shown (review rounds 1 and 2).
- Quick steer posts \`kind: instruction\`, \`to: [memberId]\`, \`broadcast: false\`; the request id is made once per text and
  reused by retries; nothing resends by itself. Hold (person-controlled), offline, a read-only or tombstoned board and a
  member who left lock Send and keep the draft; the strip shows the one-line hold note.
- Attention: unresolved emergency, blocked, urgent and unanswered asks, one per \`rootEventId\`; settled by a \`resolved\`
  receipt (\`read\` is not resolved) or a \`replyTo\` answer/done/decision reference; the person's own posts never count.
  Items seen while the board is open stay (dimmed) until it closes (\`holdThreadPriorityRank\`).
- The "new" divider pins this device's last seen seq (else the owner's \`lastReadSeq\`) when the board opens.
- "Handoff" for a Bot Inspector task means: the task is a non-owner member of the bot's own board
  (\`slot-features/bot-inspector/boardHandoffs.ts\`); the detail shows the newest instruction addressed to it and its
  newest report.
- Bundle: the thread route holds the capability check and one lazy component (\`LazyBoard\`, \`BoardSurface.tsx\`) for the
  entry and the overview; the board store, UI, CSS and strings load with that chunk. The handoff detail is its own chunk,
  checked by \`LAZY_FACADE_BUDGETS\` in \`apps/web/scripts/check-entry-bundle.mjs\` (<= 26,000 B gzip).
- Colors: the web app defines \`--goat2-accent-blue\` / \`--goat2-danger\` (not \`--signal-*\`); color only marks ask,
  urgent, blocked, emergency, the "new" divider and focus.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| \`goat2_board_c6_web_ui\` | C06-Web lead | web/desktop board UI | see the PR head (2026-12-15) |

Delegated slices (Codex gpt-6.1-terra, high): i18n catalog and 9 locales; Bot Inspector handoff + bundle facade check;
fake host fixture board; board unit/component tests; review rounds 1-2.

## Verification Proofs
On the merged head (after \`origin/goat2\` \`9676676b14\`):
- \`node apps/web/scripts/check-entry-bundle.mjs --report\` on \`origin/goat2\` and on the head: entry closure 4,839,062 B raw /
  1,426,122 B gzip on both (+0 B raw, +0 B gzip); threads first frame 2,922,626 -> 2,923,019 B gzip (budget 2,934,000);
  threads with a terminal drawer 2,959,512 -> 2,959,897 B gzip (budget 2,960,000); bot-inspector chunk 22,964 -> 23,970
  (budget 26,000); board-handoff-detail chunk 2,586 B gzip (budget 26,000). Lazy English keys in the entry: 0.
- Playwright \`apps/web/e2e/thread-board.spec.ts\` (fake host fixture on \`t-copy\`), Light and Dark: populated board (goal,
  4 outcomes, needs-you strip, "new" divider, external badge with no element made from its text), \`#seq\` preview and
  jump, Quick steer, Escape closes the popover then the board, focus back on the entry, composer draft kept, 0 console and
  page errors -> 2 passed.
- Review regressions red before the fix, green after: \`apps/web/src/features/board/boardState.review.test.ts\`.
- Gate results for the PR head are in the PR description.
- NOT RUN: the packaged desktop app against a live host with a real board (the web e2e runs on the fake host); a
  Windows build; \`ci:full\`.

## Open Gaps
1. P2 (review round 1): a members snapshot answered after a live \`member\` update can overwrite it until the next reload;
   next step: apply member updates with their seq and keep the newer.
2. P2: the Bot Inspector handoff map loads once per inspector subscription (no live refresh on new joins).
3. Boards of threads on another machine need machine routing on the wire (#6097 gap 3); the entry stays local-only.
4. Live receipts (\`BoardUpdate::Receipt\`) are not pushed by the host yet (#6097 gap 1), so delivery states show what the
   reads carry.

