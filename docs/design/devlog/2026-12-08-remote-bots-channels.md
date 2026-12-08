# Remote Settings > Bots & Channels over Pen 2

## Goal

Owner direction (coordinator page split): Settings > Bots & Channels works for any machine of the mesh from the home
window. The page had no machine selector: it always showed the connected host's bots and Slack channel, so another
machine's bots could only be set up in GOAT on that machine.

Baseline: origin/goat2 `fb1e35c00f` (after #4457 Memory).

## Design

- Contracts: `create_bot`, `update_bot`, `archive_bot`, `restore_bot`, `delete_bot` and `slack_channel` gain a closed
  optional `machine`; a new closed read `list_bots` answers `bots` (archived ones included, boxed in `CommandValue`).
  `host_status.remoteBots`.
- Capability `ui_remote_settings.bots_channels/1`, `RemoteMachineSurface::BotsChannels`, `remote_outdated` before send.
- Owner: the frames run through `PeerRpcBody::UiSettings` as the person's own commands, request keys scoped per sending
  machine (a retry replays). `ManageSettings` and `ControlThreads` for every frame: the bots run agents there and
  the Slack channel drives them. Replies pass the peer filter; Slack tokens typed at home are stored on the owner only
  (the settings reply never carries a token). Phones: `LocalUiOnly` for every machine-targeted bot frame.
- Hidden values: a bot's name, purpose or instructions holding a value the filter hides shows `[REDACTED]` at home;
  the owner refuses a remote edit of such a field unless it repeats the current text (same rule as Memory, #4457).
- Web: the page is machine-scoped (single machine, like Providers and Devices). For another machine,
  `RemoteBotsScope` reads `list_bots` every 5 s and after each change, gives the page a scoped client (bot and Slack
  commands carry the machine; a command already naming a machine passes; anything else is refused at home) and that
  machine's provider list for every model picker (`get_machine_new_thread_options`). An older home host or an
  offline machine shows a notice.

## Review

Terra xhigh: APPROVE, no P0/P1. P2 fix forward: the hidden-field guard reads before the bot write lock; `slack_channel`
skips request-key dedupe (locally too), so a very late configure retry could undo a later disconnect.

## Check

- `cargo test -p goat2-host --test remote_bots`: 6 passed (create, list, rename, archive, restore from A land on B only, a
  retried create replays; without `ControlThreads` or `ManageSettings` refused; roles refused; `LocalUiOnly`; older
  owner `remote_outdated`; a hidden value in a bot's instructions is not overwritten, red without the guard).
- `apps/web` `BotsChannelsRemote.test.tsx`: 3 passed, red on base.
