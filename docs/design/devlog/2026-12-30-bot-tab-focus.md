# Composer focus for a new Hub chat (#7738)

At `23c360e4e4959274962967729df0e19fdcedac04`, both entry points in
`apps/web/src/bot-home/BotChatTabBar.tsx:102,234` reach the one-frame check in
`BotChatTabs.tsx:67-80`. The cold-card branch in `apps/web/src/app/Workspace.tsx:656-660`
also remounts the tab strip. GOAT 1 at `bd37d35b333`,
`apps/web/src/components/chat/useComposerFocus.ts:6-15`, schedules one frame and
has no equivalent Hub tab lifecycle.

Keep the strip mounted while the card loads. Scope the observer to its column and
cancel on focus movement, selection, another action, unmount or a ten-second limit.
The editor, keybindings, geometry, colors and motion stay unchanged.

Observed with the demo host and the new regression cases on the baseline, both
`+` and `Ctrl+T` missed focus after the roster delay. With the fix,
`pnpm --filter @goat2/web vitest run src/bot-home/BotChatTabs.test.tsx src/bot-home/BotChatTabShortcuts.test.tsx`
passed all 16 cases, including a separately delayed card and moving focus to another control.
The delivery report pins final checks to the bundled commit.
NOT RUN: live two-machine QA or hosted CI. This lane delivers a local bundle.
