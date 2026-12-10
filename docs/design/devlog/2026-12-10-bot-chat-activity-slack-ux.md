# Bot chat as a conversation, one Activity surface, and Slack's logo (web and mobile)

Opened 2026-12-10. Lane B10-UX-3+4. Base `origin/goat2` f48419252fd, branch `goat2_b10-ux-3-4-bot-chat-activity-mobile-slack`.
Frontend only: `apps/web`, `apps/mobile`. The host side (Slack defaults, wake policy, restart quiet) belongs to the
sibling lane B10-UX-1+2.

## Goal

- The bot chat shows the conversation and the person's decisions, never raw tool work, on the web (main chat and a bot
  conversation opened in Split) and on the phone (main chat and a task's view).
- The bot's background work reads in one place: four counts (Needs you, Running, Slack, Done), Slack conversations in
  their own list, and the Active Work pill marking Slack work.
- Slack shows its own logo everywhere it is named; a new Slack connection defaults to Full Access in the web settings model.

## Decisions

- Standalone timeline events reach the bot chat by allowlist (run end, engine error, handoff ask, secret request)
  instead of a denylist, so an event type a newer host adds stays in the thread view (`apps/web/src/bot-home/botChatRows.ts`).
- A bot thread (`kind: "bot"`) opened in Split gets the bot chat rows; the pane's Full button keeps the trace one click
  away (`apps/web/src/threads/thread-mode/ThreadColumn.tsx`).
- A Slack conversation is recognised by the host-assigned id `thr_slack_*` with kind `bot`, never by its title
  (`apps/web/src/bot-home/botActivity.ts`, `apps/mobile/src/features/goat-bot/mobileBotLiveStatus.ts`).
- Activity counts put each piece of work in exactly one bucket and read the work ledger as the Tasks list does
  (R1 review P2, fixed in 6de26ce5919).
- Mobile drops the inline steps lines from the chat altogether; a task's steps stay in its Peek from Home
  (`GoatBotStepsMark.tsx` and `useGoatBotActivityMarks.ts` removed).
- The one-click "Create Slack App" manifest link already existed on both web and phone; this lane leaves it as is.
- Phone token entry for Slack stays on the desktop: the phone socket refuses `configure` (host policy, not this lane).

## Verification (observed 2026-12-10)

- `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: exit 0, no ceiling raised. `pnpm check:i18n`: 0 problems.
  `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Web vitest: botActivity, BotActiveWorkPill, botChatRows, BotChatCleanView, BotInspector, BotOverviewTasks,
  SplitThreadDialog, SlackSettingsPage, SlackSetupWizard, ChannelsSettingsPage: all pass. The Split test fails with the
  `ThreadColumn.tsx` change reverted.
- Mobile vitest: GoatBotScreen.activity, MobileBotActiveWorkPill, MobileBotChannelsRow, SettingsChannelsRouteScreen,
  mobileSlackChannel, i18n catalogs: 38 pass.
- Live web check in GOAT's browser against the prototype demo scene `?fake=bot-slack-activity`: buckets, Slack &
  channels list, Split shows only question and answer, full thread view keeps the folded work.
- Review R1 (codex gpt-6.1-terra xhigh): no P0/P1; three P2s, two fixed (bucket exclusivity, ledger), one left
  (new CSS follows the file's existing px-with-token-fallback style).
