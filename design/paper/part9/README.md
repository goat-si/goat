# Part 9 mobile boards (Paper export)

Source: Paper file `01M8GDWPDQSBBWW8RMTG12PGCC`, page "모바일 (봇 · 스레드 · 칸)" (`p-5-1`), exported 2026-11-30 via the
in-page API (`get_jsx`, `includeNodeIds:false`) + 1x JPG. Mobile is the one Part whose Paper boards come first (Jun 2026-11-30).
See `manifest.json` for every board id, name and size. The board N2 on the page holds the decisions and open questions.

## Decided (Jun 2026-11-30)

- Bottom tabs: **Bots · Threads · Inbox · Library** (confirmed, no longer a proposal).
- GOAT 1's Pulls and Usage tabs are **not tabs** and not under Library: they sit in the top-left account button menu, at the
  same level as Settings (account header, Pull requests, Usage, Settings, Help, Sign out). Each opens a pushed screen with a
  back button. Boards: A3 (menu open), U2 (Pull requests), U1 (Usage).
- Blue (#0169CC) is only the single "needs you" dot; charts and status labels don't use it.

## Grounding: GOAT 1 mobile at `916b5ccc1b2` (`apps/mobile`)

| Token | Value | Source |
|---|---|---|
| Screen / card | `#FFFFFF` | `generated-uniwind-themes.css:20` (`--color-screen`) |
| Foreground | `#0D0D0D` | `generated-uniwind-themes.css:36` |
| Muted text | `#5D5D5D` | `generated-uniwind-themes.css:38` |
| Border / divider | `#ECECEC` | `generated-uniwind-themes.css:40` |
| Focus / needs-you blue | `#0169CC` | `generated-uniwind-themes.css:41` |
| Grouped card | `#F3F3F3` | `generated-uniwind-themes.css:24` |
| Bot message / person message | `#EEEEEE` / `#0D0D0D` (white text) | `generated-uniwind-themes.css:17-18` |
| Composer send | `#080808` | `generated-uniwind-themes.css:11` |
| Warning / danger text | `#BB4D00` / `#C10007` | `generated-uniwind-themes.css:64,67` |
| PR open / merged / closed | `#3B6E59` / `#644AAA` / `#98443B` | `generated-uniwind-themes.css` (`--color-pr-*`) |
| Type scale | 11/14, 12/16, 13/17, 14/19, 16/23, 18/23, 21/28, 26/32, 30/36 | `src/lib/typography.ts`, `global.css` `@theme` |
| Font | System (SF Pro), weights 500/600/700 | `global.css` (`--font-sans: "System"`) |
| Radii | card 16, iOS group 24, toast 26, glass 32 | `src/lib/designTokens.ts` |
| Approval / question / decision card | radius 20, 1px `#ECECEC`, padding 16, title bold 18/23 | `features/threads/PendingApprovalCard.tsx:184`, `features/decisions/DecisionDurableCard.tsx:24` |
| Approval buttons | Allow once · Allow session · Decline | `features/threads/PendingApprovalCard.tsx:43-45` |
| Question card | Submit answers · Dismiss without answering; custom answer box min-h 54, radius 16 | `features/threads/PendingUserInputCard.tsx:228,236`, `features/decisions/DecisionsRouteScreen.tsx:269` |
| Thread row | px 20 · py 10, favicon 15, title 16/23, 2nd line 13/17 | `features/threads/thread-list-v2-row-appearance.ts`, `thread-list-v2-row-meta.tsx` |
| Section header | 13 medium muted + 1px line, mt 16 · mb 6 | `features/threads/thread-list-v2-section.tsx` |
| Swipe action circle | 36 (icon 15) | `features/home/thread-swipe-actions.tsx:49-50` |
| Composer | px 14, control row 44, buttons 30 | `features/threads/ThreadComposer.tsx:617,905,911` |
| Browser float | radius 16, 1px border, close 24 on black/55 | `features/browser/ThreadBrowserFloat.tsx:101,135` |
| Usage | Cost/Tokens toggle, provider cards radius 24 on `#F3F3F3` p16, 36px bold total | `features/usage/UsageRouteScreen.tsx` |
| Pull requests filters | Open / All PRs / projects / Filters | `features/pull-requests/PullRequestListFilters.tsx` |

GOAT 2 deltas kept from the PRD: bottom Muse card with the four tabs, one blue needs-you dot, Inbox tab instead of the
Decisions route, no Notes. iOS boards use the iOS 27 status bar (Paper's official one, black) plus a 126×37 Dynamic Island;
iPhone Duo boards (M4/M5) have no island (side camera), Fold8 boards (M6/M7) keep an Android bar.

## Boards (2026-11-30)

| Row | Boards |
|---|---|
| Notes | N2 decisions + open questions, N0 flow map, D0 design read |
| Bots + account | A1 Bots tab, A3 account menu, U1 Usage, U2 Pull requests, A2 bot chat |
| Threads | B1, B1b, B2, B3 swipe, B4 long press, B5 thread, B6 thread opened from Inbox with the approval dock, E1 empty, E3 machine unreachable (cached row) |
| Inbox + Library | C0 Inbox, E2 Inbox empty, E4 answer waiting for an offline Mac, C1 Memory, C2 file, C3 editing, C4 Files |
| Panes | M1, M2 key bar, X1-X5 (X2 is the pane overview / pinch) |
| Foldables + tablet | M4/M5 iPhone Duo, M6/M7 Galaxy Z Fold8, F1 iPad / unfolded landscape with a left tab rail |
| Connection | P1 pairing, S1 phone settings, O1 offline send, N1 lock-screen push |

Later: dark mode boards, Android Material variants, Library file preview beyond markdown.
Browser / computer-use phone views M1-M3 of Part 3 live on the Part 3 page (2QDK-3, 2QFO-3, 2QHS-3), not exported here.

## 2026-11-30 follow-up (Jun: GOAT face everywhere, Now strip, three-line rows)
- Bot faces: every bot avatar is GOAT's own face engine output (GOAT 1 `faceHead.ts` head path for the GOAT bot; member bots use `packages/bot-face` shapes in the 20-unit box with v1's eye drawing via `apps/web/src/v1/seam/goat2/face/faceArt.ts` + `memberShapes.ts`), rendered to static SVG by running that code in node. Bot set (same everywhere): GOAT (head, #2E2E30), CI Watch (bean #B4644A), Release Notes (hex #1C4FD9), Reviewer (squircle #E9782F), Browser Hand (cloud #5C9A57), Standup (shield #5F6672).
- C0 `32JK-2`: each Inbox card header shows the asking bot's face after the blue dot. N1 `32Q3-2`: app icon is the GOAT head (white on black) instead of "G".
- A1 `1HQE-2` and F1 `33RS-0`: "Now" strip on top (max 3 cards: needs-you first with Answer, then running threads with "Working Nm · machine"); hidden when nothing needs you and nothing runs (not drawn as a separate board).
- Thread rows on B1 `1HU1-2`, B1b `2XKF-5`, B2 `1HYB-2`, E3 `3323-0`, F1 `33RS-0`: three lines (title + status, one-line preview of the latest answer or what it waits on, meta).

## 2026-11-30 Jun decisions applied

- Every bot avatar is GOAT's own face from GOAT 1's face engine (`client-runtime/src/goatBot/face.ts`, `faceHead.ts`, mobile `GoatBotFace.tsx` @ 916b5ccc1b2): pinned faces, bot list, Now strip, bot chat header, Inbox cards, lock-screen push, iPad rail. The Bots tab icon in the bottom card / iPad rail is the GOAT face too (A1, A3, B1-B3, C0, C1, C4, E1-E4, F1).
- "Now" strip on top of A1 and F1: up to 3 cards, needs-you first (blue dot #0169CC, one-line question, Answer), then running threads (Working 3m, machine, provider logo); hidden when nothing needs you and nothing runs (note on N2).
- Thread rows are three lines everywhere (title + status slot, preview line, meta line), GOAT 1 ThreadListV2.
