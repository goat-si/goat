## Summary

Settings > Bots & Channels had no machine selector: it always showed the connected host's bots and Slack channel, so another machine's bots could only be set up in GOAT on that machine. With this change the page applies to one machine at a time, like Providers and Devices. For another machine of the mesh the home window lists that machine's bots and creates, edits (identity, model, instructions, tools, backup models, memory isolation), archives, restores and deletes them, and sets up its Slack channel. That machine's bot store and Slack bridge do the work.

- **Contracts:** `create_bot`, `update_bot`, `archive_bot`, `restore_bot`, `delete_bot` and `slack_channel` gain a closed optional `machine`. A new closed read, `list_bots`, answers `bots` (archived ones included; boxed in `CommandValue`). Adds `host_status.remoteBots`, a round-trip fixture, and regenerated TS and schema. The existing call sites pass `machine: None`.
- **Capability `ui_remote_settings.bots_channels/1`:** the home host sends these frames only to an owner that advertises it. Older owners get `remote_outdated` before anything is sent.
- **Owner side:** the frames run through `PeerRpcBody::UiSettings` as the person's own commands. Request keys are scoped per sending machine, so a retry replays its first answer. Replies pass the peer secret filter.
- **Trust:** `ManageSettings` plus `ControlThreads` for every frame, because the bots run agents there and the Slack channel drives them. Phones get `LocalUiOnly` for every machine-targeted bot frame.
- **Slack tokens:** tokens typed at home cross once to the owner's store, are never logged, and are never echoed (the settings reply carries no token).
- **Hidden values:** a bot name, purpose or instructions holding a value the filter hides shows `[REDACTED]` at home. The owner refuses a remote edit of such a field unless it repeats the current text (the same rule as Memory, #4457). Other fields still change.
- **Web:** for another machine, `RemoteBotsScope` reads `list_bots` every 5 s and after each change. It gives the page a scoped client: bot and Slack commands carry the machine, a command already naming a machine passes, and anything else is refused at home. Every model picker on the page (bot model, backup models, New bot) lists that machine's providers through `get_machine_new_thread_options`. An older home host or an offline machine shows a notice in all nine languages.

## Verification

- `cargo test -p goat2-host --test remote_bots`: 6 passed, two hosts over loopback Pen 2.
  - A create, list, rename, archive and restore from A land on B only. A retried create replays its answer (still one bot).
  - Without `ControlThreads`, list, update and Slack are refused. Without `ManageSettings`, list and create are refused.
  - Workers, voters and phones are refused, and the frames are `LocalUiOnly` on a phone socket. An owner without the capability answers `remote_outdated`.
  - A save over instructions holding a hidden value is refused while a rename goes through. This test is red without the guard.
- `goat2-contracts` (round trip, drift and the new fixture), `goat2-host-peer`, `goat2-host-core --lib remote`, `command_value_stays_small`, `goat2-host-ws`, and `goat2-host` `remote_memory`, `remote_devices`, `remote_settings`, `remote_computer_use`, `admission` and `bot_runtime`: pass.
- `cargo check --workspace --all-targets` and `cargo clippy ... --all-targets -- -D warnings` on the touched crates: clean.
- `apps/web` `src/settings src/providers src/bot-home src/host`: all pass. `BotsChannelsRemote.test.tsx` (3) is red on base, where the page shows this machine's bots.
- `pnpm -r typecheck` and `pnpm check:ratchets` pass.
- **Local Terra xhigh review:** APPROVE, no P0/P1. Two P2s are fixed forward:
  - The hidden-field guard reads before the bot write lock, so a local edit landing in between could still be overwritten.
  - `slack_channel` skips request-key dedupe (locally too), so a very late configure retry could undo a later disconnect.

GOAT 1 has an explicit "disconnect and clear credentials" Slack action (`apps/web/src/components/settings/SlackChannelSettings.tsx:253` at 916b5ccc1b2), which the P2 above concerns.

NOT RUN: a live two-machine run in the packaged app with a real Slack workspace; the full workspace suite.
