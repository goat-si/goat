# Failed marks: sidebar and Lineage (GOAT 1 parity)

Owner bugs 2026-12-04 (18:07 / 18:10 KST, desktop web): failed threads read as needing the person, the folded launch
group shows unexplained red dots that reading does not clear, and Lineage lists failed children first with a red
count that never goes away. v1 references are at `916b5ccc1b2` (`git show 916b5ccc1b2:<path>` in `~/Developer/goat`).

## What GOAT 1 does

**A failed run is not a request.** `packages/client-runtime/src/state/threadListPriority.ts:35-63`
(`resolveThreadListStatus`) puts approval and input first and keeps `failed` as its own status; only a pending
approval or question ranks a row as "needs you" (rank 0, `:163-185`). The launch fold agrees:
`packages/shared/src/threadLaunchState.ts:36-47` (`ownLaunchLift`) lifts only requests and working runs, so a failed
child is `finished` (`:106-107`), never `attention`.

**The red mark is the unread failure, and reading clears it.** The row's `Failed` pill shows only while the failure is
newer than the last visit: `apps/web/src/components/Sidebar.logic.ts:1489-1497` (`hasUnseenRunFailure`), and
`threadListPriority.ts:65-91` (`resolveThreadListRowStatus`) turns a seen failure into `ready`. The row ranks in
Priority as unread (rank 2) only while unseen (`:121-134`, `:175-184`). Opening the thread, Mark all as read
(`:234-252` `selectPriorityMarkReadTargets`) and Clear read (`:266-292`) visit it, which ends both. Settling does
not mark a completion read (v1 `apps/web/src/hooks/useThreadActions.ts:785-805` marks visited only for a wake); a
settled unread failure still overlays Priority until read. Snooze hides it until wake. The pill has a tooltip with its
label (`apps/web/src/components/ThreadStatusIndicators.tsx:627-680` `ThreadStatusLabel`).

**Folded group dots: three colors, no red, no legend.** `apps/web/src/components/sidebar/SidebarLaunchGroup.tsx:13-18`
colors `working` bg-info, `attention` bg-warning, `finished` bg-success; a failed child is a green `finished` dot.
The dots are `aria-hidden` with no tooltip (`:59-67`); the text says "N threads · N running · N need you"
(`packages/client-runtime/src/state/launchFold.ts:312-333`, failed is never counted). Children order: people, then
running, then finished, newest prompt first within each (`launchFold.ts:56`, `:261-271`), so a failed child sits
among the finished ones by recency.

**Lineage: no status ranking, failed rows are not pinned up.** `apps/web/src/components/chat/ThreadRelationshipsControl.tsx`:
rows are ordered by `orderWebThreadLineageRows` (`packages/client-runtime/src/state/threadRelationships.ts:230-255`):
parent first, merge target second, then newest created first, with no status rank. Running agents stand in their own
list above; finished ones go into "Previous agents", collapsed by default (`:478-505`). The Previous agents header shows
"N failed" in destructive text (`:166-179`, `ui/collapsible-section-header.tsx:58-62`) whenever failed rows exist;
there is no acknowledge or dismiss. A failed row's label reads "Failed" in destructive text (`:838-846`). The Launched
group lists launched threads in shell order (`:436-447`) with no status summary or failed count (`:213-273`).

## What GOAT 2 did differently (the bugs)

- `Goat2SidebarLaunchGroup.tsx` added a fourth, red `failed` dot for every failed child forever (`resolveLaunchDotState`
  ignored read state) and sorted failed children before done ones. Mark all as read visited them, but the dots stayed
  red, and nothing said what a red dot meant.
- A run whose engine could not start opens a `resend` hold ("The engine could not start. Retry or drop?", host
  `actor.rs` `start_failed_hold`) next to its failed `run.finished`. The card then says `needs_you`, and the sidebar
  row (`cardShell.ts`), Lineage (`cardLineageStatus`) and the needs-you count treated that failed run as a question
  ("Input" / "need you"). v1 shows it as a failed run.
- Lineage (`V1AgentsDetailsSection.tsx`) sorted Previous agents failed-before-done (`agents/select.ts` `compareAgents`)
  and Launched waiting, running, queued, **failed**, done; the "N failed" header counts never quieted.

## GOAT 2 rule after this change

- A failed run is never needs-you. A failed-start hold (newest request `resend` with the summary only host
  `start_failed_hold` writes, "The engine could not start. Retry or drop?", latest run `failed`, nothing running, no other ask)
  reads as a failed run in the sidebar row, the launch fold, Lineage (card fallback and the live agents projection), the
  needs-you count, notifications and Bot Home; the thread's own Retry / Drop banner is unchanged. An unconfirmed send's
  resend stays a needs-you item (O-2), also when its run later failed (host `unknown_deliveries` then a failed
  `run.finished`, actor.rs declined-start path): only the summary tells them apart on a card, and a test pins that
  summary against the Rust source.
- Launch fold dots: red only while that failed child is unread; once read it is v1's green finished dot, and failed
  children sort with finished ones by recency (v1). The dot strip has a tooltip legend naming each color and its count.
- Read, Mark all as read and Clear read clear failure marks exactly as v1 through the existing host `mark_read`
  (card `unread`); no host field was added.
- Lineage: running first (own list), then Previous agents with needs-you first, done and stopped next, failed last,
  newest first within each; Launched: needs you, running, queued, done, failed last. The "N failed" header counts
  count only unread failed children (an agent without its own thread follows its parent's read state), so they go
  quiet once read. GOAT 2 keeps v1's red "Failed" row label as the row's text label.
- Phone: `packages/v1/client-runtime/src/goat2/shellProjection.ts` builds its own shells (it never maps `resend` to a
  question) and uses v1's three-color launch dots, so it does not share this projection. (That was the React Native app,
  removed on 2026-12-23, #7118.)
