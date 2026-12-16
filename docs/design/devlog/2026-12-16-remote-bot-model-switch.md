# Remote bot model switch (Auto-Hub secondary)

## Goal

On a desktop that is not the Auto-Hub (a secondary), the synced main bot answers on the Hub. Its composer model picker
was greyed out and read-only. Done means: the picker lists the Hub's own models and changes the bot there, including
"Switch now" during a run; it stays locked with an honest reason only when this host cannot forward the change or the
Hub cannot be reached; Mobile reaching the Hub through a secondary does the same; nothing ever changes a same-id bot on
the wrong machine.

## Baseline & Audit Evidence

Baseline `origin/goat2` 054e7b82d2 (2026-12-16).

- Inferred from code: the lock is client-only. `apps/web/src/app/BotChat.tsx` `BotModelPicker` (054e7b82d2, lines
  74-118) set `onChange: null`, `onSwitchNow: null` and `lockedReason: modelChip.remoteLocked` for every bot whose
  card names a machine, with the comment "update_bot is not thread-scoped and no host forwards it".
- Inferred from code: that comment was stale. `ClientFrame::UpdateBot.machine`
  (`crates/goat2-contracts/src/subscribe/client_frame_providers_bots.rs`) exists; a host with `host_status.remoteBots`
  routes it to the named peer (`crates/goat2-host-core/src/mcp/remote_dispatch/ui_panel.rs` `ui_remote_settings`,
  surface `BotsChannels`), which needs the peer's `ui_remote_bots` capability (else `remote_outdated` before
  sending), ManageSettings + ControlThreads trust, and answers `remote_unreachable` when offline. The Hub runs the
  ordinary `update_bot` (`crates/goat2-host-core/src/bot/commands.rs`: the bot's session thread moves to the model
  first, then the profile) and the answer carries the saved `bot`. Settings > Bots & Channels for another machine
  already uses this path (`apps/web/src/host/remoteBotsClient.ts`).
- Inferred from code: the client refuses `update_bot` with `machine` when the host lacks `remoteBots`
  (`packages/goat2-client/src/remoteCommandGates.ts` `remoteSettingsCapabilityBlock`), and the Pool main route
  itself requires `remoteBots` (`apps/web/src/bot-home/poolMainBot.ts` `routeFor`).
- Inferred from code: Mobile hides the header model menu when the phone reaches the Hub through a secondary
  (`apps/mobile/src/features/goat-bot/useMobileGoatBotModel.ts` `localBotCommandsAllowed`), and client-runtime
  `updateGoat2Bot` never sent `machine`.

## Decisions

- No new wire field or capability: the existing `update_bot.machine` + `host_status.remoteBots` + peer
  `ui_remote_bots` pattern already gives mixed-version safety (older host: client refusal; older Hub:
  `remote_outdated`; offline: `remote_unreachable`). No contract regeneration and no surface-parity change.
- Web lock rule in one pure function (`apps/web/src/bot-home/remoteBotModel.ts`): a local bot is never locked; a remote
  bot's default model needs `remoteBots` (a chat tab's `change_thread` needs `remoteThreadCommands`); while the Hub's
  model list read fails, the picker shows that refusal as its lock. The existing `modelChip.remoteLocked` text stays
  the reason for an older host, so no new strings.
- `useBotModelChange` takes the machine and a callback run after a successful remote save; BotChat uses it to re-read
  the Hub roster at once (`PoolMainReader.refresh`) so the profile shown here follows without waiting for the 60 s read.
- Switch now sends `stop_thread` naming the Hub, then the update naming the Hub (same order as for a local bot).
- Mobile: `ChannelUpdateBotInput.expectedPoolOwner` (as `ChannelListBotsInput`) lets client-runtime send
  `update_bot` with the Hub's machine through the secondary; the remote profile is not merged into the paired host's
  store and the Hub roster is read again.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2 worktree branch for this task | remote-bot-model lead | Web, Rust tests, Mobile, client-runtime | pending (2026-12-16) |

## Verification Proofs

Pending until the final head.

## Open Gaps

Pending until the final head.
