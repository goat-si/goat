# Desktop commands and Pulls paging

The lane starts at `ddbb4137a37`. Each slice gets a failing screen test, a focused rerun, a gpt-6.1-terra xhigh light check and a separate squash on `goat2`. Verification includes `pnpm check:i18n`, workspace typechecking and `pnpm check:ratchets`.

| Slice | Visible behavior | GOAT 1 source at `916b5ccc1b2` |
|---|---|---|
| Right panel and workspace focus | A bound maximize command toggles the panel. F6 and Shift+F6 move keyboard focus through workspace areas in either direction, including from the embedded page. | `apps/web/src/components/chat/useRightPanelActions.ts:322`, `apps/web/src/components/AppSidebarLayout.tsx:197`, `apps/web/src/components/ReopenClosedViewShortcut.tsx:55`, `packages/shared/src/keybindings.ts:170-173` |
| Inbox and next needs-answer | Open the inbox and use Cmd/Ctrl+Shift+U to reach a pane that needs an answer. | `packages/shared/src/keybindings.ts:259` assigns Mod+Alt+Shift+J to the bot's next ask. Cmd/Ctrl+Shift+U comes from the GOAT 2 requirement in `docs/lanes/goat2_p6_keyboard.md:107`. |
| Composer host | A custom shortcut advances the draft's machine and wraps around. The command ships unbound. | `apps/web/src/components/ChatView.tsx:2802-2811`, `packages/shared/src/keybindings.ts:269` |
| Pulls paging | Older PRs stay in Authored and Review requested when the person loads another page. | `apps/web/src/components/pullRequest/PullRequestsPage.tsx:344-368` starts involvement reads after repository discovery. Lines 554–575 grow the main list. GOAT 2's partition continuation requirement is in `docs/backlog/P2.md:30-31`. |

Pulls list pagination uses the existing host list read, which accepts involvement and a cursor (`crates/goat2-host-ports/src/forge/ws.rs:712`). The review-thread comment paging entry in `docs/lanes/right_panel_git_pr.md:67` describes a separate detail-panel read.
