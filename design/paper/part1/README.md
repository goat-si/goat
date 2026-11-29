# Paper exports for Part 1 (generated, do not hand-edit)

Source: Paper file `01M8GDWPDQSBBWW8RMTG12PGCC` ("GOAT 봇 워크스페이스"), exported 2026-11-28 with the
in-page API: `get_jsx({nodeId, includeNodeIds:false})` -> `<id>.jsx`, `get_screenshot({nodeId, scale:1})` -> `<id>.jpg`.
`manifest.json` lists id, page, board name and size. Paper owns the look; code follows these boards 1:1
(docs/PAPER.md). Re-export through the design owner when a board changes; lanes do not edit Paper.

| Board | What Part 1 builds from it |
|---|---|
| 2R-1 봇 홈 — SSOT | default first screen: 44px rail (main bot only + "…"), bot sidebar, bot chat, right Overview |
| 1KL4-1 레일에 봇 추가 | rail "…" -> search popover |
| 1FKW-0 봇 고정 | pinned bot tiles at the top of the sidebar, drag to pin/reorder |
| FF-1 사이드바 접힘 | collapsed sidebar |
| 12P-1 콜드 스타트 | send-first: "Sent · GOAT starts when … connects" |
| 25D-0 작업 열림 | worker threads in the right panel (Overview -> Threads) |
| U8-1 상태 노트 | state rules (blue dot, counts, faces) |
| 2D0-1 봇 얼굴 | face shapes/colours, `@goat2/bot-face` |
| 2PU-1 새 봇 | new bot face picker |
| 1N65-1 T0 스레드 모드 첫 진입 | v1 Activity sidebar + v1 composer; GOAT 2 adds the "Updating · N of M machines" line |
| 1NEM-1 T1 스레드 Chat | v1 thread view: Activity sidebar (Priority/Threads/Working), breadcrumb header, timeline (user bubble, Worked for fold + work rows, reply, Working for), v1 composer |
| 1OXX-1 T4 대기 메시지 | T1 + v1 QueuedRunsControl banner (Queued, count, row with Edit / Steer / Delete) |
| 1NPV-1 T2 멀티플렉서 2×2 | Planned (roadmap 5): panes = v1 thread column; v1 terminal-split borders; blue ring on the pane that needs you |
| 1OE0-1 T3 멀티플렉서 1+2 | Planned: same panes, 1 + 2 layout |

Re-exported 2026-11-28 ~21:35 KST after the top bar went to **40px** on every desktop board (owner: the
rail is 44px, so the top bar is 40px; supersedes the earlier 52px rule).

Rule overrides newer than some boards: one blue dot `#0169CC` + black rail counts (no red `--color-decide`
/ green `--color-done`), moving face instead of spinners, English copy first, top bar 40px.

**Thread timeline rendering is GOAT v1's, not redrawn:** the working row, work-log groups and fold labels
in C2Y-0 / 1MFK-1 are illustrations. Lift v1's components as-is (`~/Developer/goat` `origin/dev`
`apps/web/src/components/chat/`: `TimelineWorkGroupRows.tsx` `WorkingTimelineRow` ("Working for <timer>",
shimmer, bottom border), work-log entry rows, `TurnFoldLabel.tsx` ("Worked for {duration}")), record them in
`docs/PROVENANCE.md`. The boards decide layout around the timeline, v1 decides how the timeline looks.

**The old prototype UI** (apps/web before lane F: 290px list sidebar, no rail, red "Needs you") is obsolete.
These exports are the latest UI.

**Thread mode boards redrawn from GOAT v1 code (2026-11-28 ~22:20 KST).** T0, T1, T4, T2, T3 were rebuilt from a
code-derived spec of v1 `origin/dev` 916b5ccc (`components/Sidebar.tsx` Activity view, `chat/ChatHeader.tsx`,
`MessagesTimeline.tsx`, `TimelineWorkGroupRows.tsx`, `WorkLog.tsx`, `TurnFoldLabel.tsx`, `ChatComposer.tsx`,
`ComposerSurface.tsx`, `QueuedRunsControl.tsx`, Solar Linear icons, `-apple-system` font). Only the GOAT 2 frame
(40px top bar, 44px rail) and the Updating line are GOAT 2. v1 keeps its own colours inside the timeline and composer
(diff +/- counts, Full access chip, stop button); the "Approval" label is GOAT 2 blue. When code and board differ on a
v1 component, v1 code wins.

**Workspace reaches the window bottom (owner, 2026-11-28 ~22:35 KST).** The sidebar and main pane run flush to the
bottom and right edges of the window: no 8px bottom/right inset; the workspace keeps its rounded **left** corners (top-left and bottom-left, 14px)
and has **no bottom or right border line**: borders are top + left only, so the bottom-left curve ends cleanly at the
window's bottom edge (owner correction ~22:35 KST). All desktop boards were changed and the bot home
boards re-exported.

**Bot chat fixes from Grok Bot hands-on (owner, 2026-11-28 ~23:00 KST, Grok Bot 1.3.x desktop).** Applied to every bot
home board:
- Bot replies sit in a gray bubble (`#F0F0F0`, radius 18, 9/14 padding, max 560px, 15/23 text), as the PRD bot-reply
  rule says ("말풍선 하나"); before, bot text was unbubbled like a thread transcript. User messages stay a dark pill on the right.
- The composer had an empty 28px placeholder where the send button belongs; it is now a black round send button with an
  up arrow (Grok: black circle, arrow up).
- The task row ("Review #7712 · worked for 4m 12s") is a centered quiet event line like Grok's "Messaged 5 agents" /
  "Created 3 routines", no divider; clicking it still opens the task in the side panel (25D-0).
- The decision card is limited to the bubble column (max 560px, left-aligned).
Not changed (open, owner to decide): Grok shows the bot name as a floating centered pill that opens details and keeps
the details panel closed by default; GOAT 2 keeps the name in the 40px top bar and the panel open on 2R-1.

**Needs-you requests dock at the composer (owner, 2026-11-29), lifted from GOAT v1 `ComposerPendingApprovalPanel`,
`ComposerPendingApprovalActions`, `ComposerPendingUserInputPanel` and `ApprovalDockBanners`.** A decision, approval,
question or sign-in request no longer sits as a card in the transcript: it docks directly above the composer, same
width, until it is answered, expires or is withdrawn (no dismiss for approvals). The transcript keeps one quiet line
("Asked: Merge PR #7712 into main? · waiting"). Applied to the bot home family (2R-1, 1KL4-1, 1FKW-0, FF-1, U8-1, 12P-1,
25D-0, MB-1). New states board `2TLS-3` "D · Needs-you dock": command approval (Decline / Approve, More = Always allow
this session / Cancel, `1/2` when several), file change approval, question with options (1/2, Back / Next, dismiss),
sign-in code / secret request, and three or more waiting collapsed to one "N approvals need you" row with Show (v1
shows up to two in full). Labels keep v1's warning colour (`--warning`, amber-500). Thread boards T1/T4 show no
request, unchanged.

**Dock = the composer's top drawer (owner, 2026-11-29, per `structure/70_needs_you_dock.md`).** Redrawn: the request
lives inside the composer frame (one rounded box: drawer on top, hairline, input row), not a card above a second box.
Bot decisions are questions (options with descriptions, recommended marked, `1`-`9` key hints); the input is the custom
answer ("Type your own answer, or leave this blank to use the selected option") and the primary button replaces Send
("Submit answer"; "Previous" + "Next question" from question 2). `2TLS-3` samples: question 2/3, choice-only question
(input disabled: "Choose an option above"), sign-in code, command approval (input: "Send a message to decline and
redirect the agent"; More / Decline / Approve), file change approval, child-thread approvals collapsed to one row.
Approval labels keep v1's warning amber. Stray tooltip nodes removed from 2R-1.

**No placeholder icons (2026-11-29).** Solid squares/circles that stood in for icons were replaced with real SVGs: thread-row and model-chip provider marks = the OpenAI mark from v1 `Icons.tsx` (rows 14px #0D0D0D at 60% opacity, as v1 `ProviderInstanceIcon` grayscale opacity-60); the sidebar GOAT mark = v1 `assets/prod/logo.svg`. Regenerate parts from these exports.

Thread sidebar per structure/72 (v1 launch fold, t3code settled shelf): `1NEM-1`, `1N65-1`, `1OXX-1` sidebars = Pinned / Priority (launcher row + summary line + dots, expanded children) / collapsed `Threads 128` fold; `2YFK-4` (T5) = collapsed parent, expanded parent (+2 more), fold collapsed, fold expanded (10 slim rows + Show more), finished group in the fold.

Sidebar redrawn from v1 SidebarThreadRow (DECISIONS 2026-11-29): `1NEM-1`, `1N65-1`, `1OXX-1`, `2YFK-4` thread lists = v1 two-line card rows (SidebarThreadRow.tsx:1183-1455, status slot :601-656/:1294-1344, Solar Linear icons from components/solar/solar.generated.ts), v1 SidebarLaunchGroup summary line, v1 SidebarPriorityHeader, v1 collapsible shelf header for the Threads fold; GOAT 2 deltas only: needs-you = #0169CC, done dot and finished launch dots green, running launch dot = grey ring.

Timeline + composer redrawn from v1 code (DECISIONS 2026-11-29): `1NEM-1`, `1N65-1`, `1OXX-1` main columns = v1 MessagesTimeline rows (user bubble, TurnFoldTimelineRow, WorkLogRow tool rows, WorkingTimelineRow, ChatMarkdown answer with MarkdownTable + MarkdownCodeBlock) and ChatComposer footer (attach, Full access, model chip, bare effort label, send/stop) with QueuedRunsControl banner on T4; Solar Linear icons from components/solar/solar.generated.ts, Codex mark from packages/provider-icons.

New-thread hero + sidebar top from v1 code (2026-11-29): `1N65-1` main column = v1 draft hero (DraftHeroHeadline.tsx:394-415 + DraftHeroProjectHeading.tsx: "What should we build in" + pickerMuted project picker "goat" + "?", "or start without a project" InlineButton muted), centered ChatComposer card (attach, Full access ShieldAlert amber, ContextWindowMeter empty ring r 9.75, Codex mark "6.2 Sol", effort label "Low Fast", ComposerVoiceButton mic, disabled send), BranchToolbar context strip ("New worktree · jun's Mac Studio" with MacStudio + FolderGit icons, "Select ref"; BranchToolbar.logic.ts:115/:245) and the thread-details panel card top right (run context, Open in Cursor with v1 CursorIcon, Add project script ProjectScriptsControl.tsx:370-383, Select ref). `1N65-1`, `1NEM-1`, `1OXX-1` sidebars: v1 SidebarThreadHeader search row (Search + project-scope FolderIcon + SquarePen compose) then v1 SidebarPriorityHeader (`Priority (N)` + menuDots + listCheck "Clear read threads") first, Pinned below Priority as in v1 Sidebar.tsx:3131-3208. No decision row in the sidebar (owner rule: decisions live in the Inbox).
