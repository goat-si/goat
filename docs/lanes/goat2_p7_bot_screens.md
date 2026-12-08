# goat2_p7_bot_screens: Part 7 bot screens (UI half)

Scope: PRD part7/index done-conditions 2, 3, 5, 6, 8 and the UI parts of part7/lifecycle, work, routines and
multi-bot. Host behaviour (session rotation, stall detection, missed-fire policy, proposals) belongs to the host lanes;
where a screen needs a host event that does not exist, it is recorded here as BLOCKED-on-host with the missing event.
PRD text stays in the private design repo; sections are cited by name only.

Audit base: origin/goat2 @ 9cce85520b2 (2026-12-05).

## Verdict

| Item (scope bullet) | Verdict | Evidence / missing host event |
|---|---|---|
| 2a. Bot settings: purpose edit | LANDED | Settings > Bots identity card edits purpose through update_bot (web S2e 3ddbe45c8c, mobile S2f ab50b64a3e; `apps/web/src/settings/bot/botSettingsModel.ts`, BotSettings.test.tsx). The host replaces the session on an identity change (S1a 6dffd59b94). |
| 2b. Tools edit; a run stopped by a tool change shows "stopped: tools changed" with the reason | PARTIAL (web built, waits for host S1) | Host half: goat2_p7_host_events S1 (BotProfile.tools, update_bot.tools, run.finished stoppedBy tools_changed, card latestRunOutcome tools_changed + latestRunReason). Web: Settings > Bots > Tools (`apps/web/src/settings/bot/ToolsCard.tsx`, lifted from GOAT 1 GoatBotToolsField.tsx), shown only with host_status.botTools (asked of the host lane; until the host sends it the card says the host cannot limit tools); the task row and Work Peek name the stop with the host's reason (ToolsCard.test.tsx, BotOverviewTasks.test.tsx, WorkerPanel.test.tsx). Lands after S1. Mobile Tools editor: not built yet. |
| 3. Right panel lists all of a bot's jobs | LANDED list (a9f8fda6dc, b6c0e72112); ledger statuses built | The bot inspector's Tasks list shows every worker. With the host's work ledger (goat2_p7_host_events S5 a3abf939a5, behind GOAT2_BOT_WATCHDOG, host_status.botWorkLedger) the rows also name No progress with its duration, waiting for a usage reset (and when it resumes), queued work that has no thread yet, and deliverables done of total (`BotOverviewTasks.tsx`, store `botWork` from `bot_work_changed`; BotWorkLedger.test.tsx, BotOverviewTasks.test.tsx, store.test.ts). Waiting for you keeps the existing Needs you wording. Deliverables show only once the host fills them (definition pending with the owner). |
| 5. One-time "looks stuck: stop / wait" line | Built (Stop via Work Peek until host S2b work_stall_stop lands) | Host half goat2_p7_host_events S2 (64f9025ecf9, behind GOAT2_BOT_WATCHDOG, host_status.botStallAlerts): one user.notified notice (source watchdog, stall {threadId, runId, lastActivityAt}) per quiet stretch on the bot thread, work_stall_wait. Web: the notice is a quiet system line in the bot chat, never a reply and never a read receipt (projectThread.ts, botChatText.ts isHostNotice; routine notices too); `BotStallDock.tsx` above the composer offers Open task (Work Peek, where the person sees the worker before using its Stop, itself not run-fenced yet) and Keep waiting (work_stall_wait) while the ledger still has that worker at no_progress since that lastActivityAt (BotStallDock.test.tsx whole App, BotGrokUx.test.tsx, projectThread/botChatText tests). |
| 6a. Routines list | LANDED | Settings > Routines list with create / pause / run now, last result and next time (972772432e, S3a c6627f2ea2; RoutinesSettingsPage.test.tsx) and the bot-home Routines card (S2i 9e02a33ad5; BotOverviewRoutines.test.tsx). The check-only/work and active-hours columns from PRD part7/routines "screens" are blocked: `ScheduledTaskView.routineMode` is always null (host-ports scheduled_tasks/mod.rs sets None), and the active-hours timing the host stores is not on `ScheduledTaskView`. |
| 6b. No burst replay | LANDED (host) | `claim_due_tasks` (host-ports scheduled_tasks/store.rs) moves an overdue task past its half-period grace forward without firing. |
| 6c. "Missed" line | BLOCKED-on-host | The skipped firing is not recorded anywhere. Missing: a missed-firing record, e.g. `ScheduledTaskLastRun { status: "missed", requestedAt }` in recentRuns plus a `routine.missed { scheduledTaskId, dueAt }` line on the bot thread for the grey conversation line (PRD part7/routines "missed firings"; GOAT 1 scheduledTasks/Schedule.ts:72-80 @916b5ccc1b2). |
| 8a. "Create a Standup bot?" proposal card in the dock | BLOCKED-on-host | GOAT 2 has no bot proposal contract. Missing: `bot_proposal_changed { proposal: BotProposal { proposalId, name, face, purpose, instructions, reason, expiresAt, status } }` and a `resolve_bot_proposal { proposalId, accept }` command (GOAT 1 channel.bot_propose, contracts botProfile.ts:70-83, server channelBotProposals.ts @916b5ccc1b2). UI to lift once it exists: GOAT 1 apps/mobile/src/features/goat-bot/GoatBotProposalCard.tsx @916b5ccc1b2. 2026-12-09: the host serves `list_bot_proposals` / `resolve_bot_proposal`; its unread `bot_proposal_changed` push was removed (devlog 2026-12-09-unwired-frames-ratchet-lock), so the card lane adds a live push back together with the client that reads it. |
| 8b. Member bot appears in rail search | LANDED | Rail "…" popover filters every bot, members included (30b71c05d8, `RailMorePopover.tsx`); Cmd+K palette finds member bots (ba5ba0fb0f, v1CommandPalette.test.tsx "finds live GOAT 2 bots"). This lane adds RailMoreBotSearch.test.tsx: the whole App over the demo host, the rail "…" search narrows to a member bot by name, and a member bot created while the app is open (host bot_changed, the same path an accepted proposal takes) appears in it. The test was checked red by dropping member bots from the popover in App.tsx. |

## Notes (fix forward, not blocking)

- The rail "…" popover matches a bot's name and its live status line, not its purpose; GOAT 1 has no rail bot search
  (no match at 916b5ccc1b2), so there is no parity reason to change it.
- RailMorePopover's text ("Search bots", "Filter bots…", "No matching bots.", "Pin", "Pinned", "Always on rail") is
  English-only and outside the web catalog: an i18n lane item.

## Lifts

None in this lane: the only code is a screen test. No docs/PROVENANCE.md row.

