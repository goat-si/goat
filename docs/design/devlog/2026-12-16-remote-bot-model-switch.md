# Remote bot model switch (Auto-Hub secondary)

## Goal

On a desktop that is not the Auto-Hub (a secondary), the synced main bot answers on the Hub. Its composer model picker
was greyed out and read-only. Done means: the picker lists the Hub's own models and changes the bot there, including
"Switch now" during a run; it stays locked with an honest reason only when this host cannot forward the change or the
Hub cannot be reached; nothing ever changes a same-id bot on the wrong machine. Mobile reaching the Hub through a
secondary is a separate host slice (see Decisions and Open Gaps).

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
- A failed read of the Hub's model list is read again every 15 s while shown (`apps/web/src/providers/machineProviders.ts`),
  so a Hub that comes back unlocks the picker without a reconnect (review round 1, P2).
- Mobile relay left out of this change (review round 1, P1, lead decision): a paired phone's `update_bot` with
  `machine` is `LocalUiOnly` (`crates/goat2-host-ws/src/ws/phone_policy.rs`) and the host refuses it before routing
  (`crates/goat2-host-ws/src/ws/connection.rs`); only `list_bots` has a phone path, the owner- and generation-bound
  Hub read in `crates/goat2-host-ws/src/ws/phone_roster.rs`. A client-only relay (tried in this branch, then reverted)
  would be refused at the secondary. A phone write needs its own host path mirroring that read (request and reply
  digests bound to the live Pool owner, a model-only apply on the Hub, a mesh capability for older peers) and its own
  review. A phone paired directly to the Hub already changes the bot's model (unchanged).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/3e9d0ecf | remote-bot-model lead | Web, Rust tests | see the PR head (2026-12-16), not landed |

## Verification Proofs

Observed on the Linux lane machine on the PR head (the Rust proofs on db7342657f, whose crates are unchanged since):

- `cargo test -p goat2-host --test remote_bots` -> 9 passed, 0 failed (3 new: the Hub's main bot model changes there and
  its session thread runs the new model while this machine's same-id main bot keeps its own; offline -> `remote_unreachable`
  naming the machine, nothing changes; older peer -> `remote_outdated`). These lock existing host behavior; they were
  not fail-before tests (the host already forwarded the frame).
- `cargo clippy -p goat2-host --all-targets -- -D warnings` -> exit 0.
- Web: `apps/web/src/bot-home/BotChatRemoteModel.test.tsx` unlock and Switch-now cases fail on the base `BotChat.tsx`
  (`expected true to be false`: the chip stayed disabled) and pass with the change; the offline case's recovery step
  fails on the base `machineProviders.ts` and passes with the retry; locked cases pass on both.
- `npx playwright test e2e/bot-remote-model.spec.ts` -> 2 passed (Light, Dark): the picker of a bot on another
  machine lists that machine's models and a pick sends `update_bot` naming it.
- `node apps/web/scripts/check-entry-bundle.mjs` -> passed; largest first-frame figure 2,955,561 B gzip (threads with a
  terminal drawer; budget 2,960,000).
- `pnpm --filter @goat2/web test` -> 1337 files, 8951 passed, 1 skipped; web `tsc` exit 0; `pnpm check:ratchets`,
  `pnpm check:parity` (0 findings), `pnpm check:i18n`, oxlint on every changed TS file, `node scripts/check-discipline.ts`
  (0 findings) and `git diff --check` pass.
- Independent review round 1 (Codex gpt-6.3-astra, high) on db7342657f: P0=0 P1=1 (the Mobile relay above); round 2
  on the PR head before the push.

NOT RUN: an Auto-Hub pool of two live machines driven end to end (the tests above use a two-host loopback mesh and fake
hosts). No `apps/mobile` file changes in the final diff, so no simulator proof applies.

## Open Gaps

1. Mobile through a secondary (phone not paired to the Hub): the header model menu stays hidden, as before. Next step: a
   host slice for a phone-scoped, owner-bound, model-only `update_bot` relay (secondary admission in
   `phone.rs` like `list_hub_bots`, a Hub-side check like `phone_roster::serve`, a mesh capability), then the
   client-runtime `expectedPoolOwner` input and the Mobile menus on top, with a paired-phone integration test.
2. Switch now applies the pick after `stop_thread` settles even when the stop was refused (existing behavior for local
   bots too, `BotChat.tsx`); the update then waits on the Hub's own deferral. Review round 1 rated it P2.
