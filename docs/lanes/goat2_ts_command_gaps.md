# Desktop commands and Pulls paging

The lane starts at `ddbb4137a37`. Each slice gets a failing screen test, a focused rerun, a gpt-6.1-terra xhigh light check and a separate squash on `goat2`. Verification includes `pnpm check:i18n`, workspace typechecking and `pnpm check:ratchets`.

| Slice | Visible behavior | GOAT 1 source at `916b5ccc1b2` |
|---|---|---|
| Right panel and workspace focus | A bound maximize command toggles the panel. F6 and Shift+F6 move keyboard focus through workspace areas in either direction, including from the embedded page. | `apps/web/src/components/chat/useRightPanelActions.ts:322`, `apps/web/src/components/AppSidebarLayout.tsx:197`, `apps/web/src/components/ReopenClosedViewShortcut.tsx:55`, `packages/shared/src/keybindings.ts:170-173` |
| Inbox and next needs-answer | Bind a shortcut to open Inbox. Cmd/Ctrl+Shift+U moves to the next open pane with a question or approval. | `apps/web/src/components/sidebar/DestinationRail.tsx:363-367` opens Decisions from the rail. `packages/shared/src/keybindings.ts:259` assigns Mod+Alt+Shift+J to the bot's next ask. Cmd/Ctrl+Shift+U comes from the GOAT 2 design PRD, `part6/appearance.md:118` and `ux.md:79-82`. |
| Composer host | A custom shortcut advances the draft's machine and wraps around. The command ships unbound. | `apps/web/src/components/ChatView.tsx:2802-2811`, `packages/shared/src/keybindings.ts:269` |
| Pulls paging | Older PRs stay in Authored and Review requested when the person loads another page. | `apps/web/src/components/pullRequest/PullRequestsPage.tsx:344-368` starts involvement reads after repository discovery. Lines 554–575 grow the main list. GOAT 2's partition continuation requirement is in `docs/backlog/P2.md:30-31`. |

Pulls list pagination uses the existing host list read, which accepts involvement and a cursor (`crates/goat2-host-ports/src/forge/ws.rs:712`). The review-thread comment paging entry in `docs/lanes/right_panel_git_pr.md:67` describes a separate detail-panel read.

## Screen checks and light review

- Composer cycle. The new browser regression failed on the first keypress before the change. Chromium subsequently passed all five machine-picker tests, and the shortcut resolver and dispatcher passed 31 tests. A full web renderer using the fake machine-picker host and a custom Ctrl+Alt+H binding showed This machine, cc-01 and cc-07 on successive presses. Independent light review approved `7517957ab`.
- Pulls. The screen regression failed on the repository/partition request order. The two Pulls screen/route suites passed 14 tests, including partition-only continuation and retry with the same cursor. The Chromium rail-to-Pulls test passed. Independent light review approved `09d9d5a67`. A P2 remains when the main page succeeds but an involvement page fails. The list shows an error, and affected rows can temporarily appear under Others until Load more succeeds on retry.
- Workspace focus and maximize. The original Chromium failure showed both F6 forwarding rules missing. All nine panel keyboard tests passed after the fix, including forward/reverse focus, a custom maximize binding, panel focus after maximize, and restore. A full-renderer smoke moved from composer to conversation with Shift+F6 and back with F6. Independent light check approved `1134033d5`. The Conversation region label is localized in all nine languages.
- Inbox and next needs-answer. The Playwright regression failed on the original renderer because the visible question had no focused control after Ctrl+Shift+U. With the fix, a bot question and a split thread approval trade focus, and a custom Inbox shortcut opens the Inbox screen. A waiting pane can take focus while another pane keeps its draft. Both chords also follow the configured bindings when a browser page has focus. The two command labels are available in all nine languages.

| Landing | Result |
|---|---|
| `d80f1702c14` | Composer machine cycle |
| `5473bf3eab2` | Pulls involvement paging |
| `a63ad1a9159` | Workspace focus and right-panel maximize |
| This slice (`goat2_ts_command_gaps_inbox`) | Inbox and next needs-answer pane |

All four slices use existing host reads and actions. Chromium checks used a fake host or preview bridge. Embedded Electron guest-key delivery was exercised at the forwarded-command boundary.
