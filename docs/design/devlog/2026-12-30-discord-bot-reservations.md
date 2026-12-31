# Discord automation questions

## Scope and evidence

Carry [#7938](https://github.com/goat-si/goat/pull/7938) at `1df0466daf58384543bebf031517afc9eda68191`
for [#7891](https://github.com/goat-si/goat/issues/7891). Compared the twelve files against
`a83d0895eff54c06bc0cab672c6700077d8f2706` and adapted the change to `goat2` at
`fdf5020d277546f37dc11bd88f3a2c9fbf56e843` on `feat/discord-bot-7891-carry`.

GOAT 1 `bd37d35b333b06b79ef3de8c69716730300e1510` has no Discord reply address in
`packages/contracts/src/channelCommon.ts:48–72`. Its `apps/server/src/channels/slack/slackEventMapping.ts:242–250`
rejects bots and self echoes. The opt-in is specific to the Discord Gateway.

## Decisions

- Use the [host launch policy](../../../crates/goat2-host-channels/src/discord/BOT_MENTIONS.md).
  The desktop forwards inherited host variables at `apps/desktop/src/main.ts:231` and
  `apps/desktop/src/hostSupervisor.ts:760–772` on the carry base. Child processes use the host
  runtime scrub list. No Settings key, control action, wire field, client or localized UI changes.
- Check the [message](https://docs.discord.com/developers/resources/message) mention list and
  leading user mention together. A [thread](https://docs.discord.com/developers/topics/threads)
  receives messages at its own channel ID. Keep the sender's conversation separate from people
  and other bots, and keep the existing external input source and permission ceiling.
- On the carry base, `crates/goat2-host-core/src/core/host_bot.rs:361–379` reports acceptance
  before the Hub confirms the write. Track that boundary separately from final confirmation.
  Pin the reply destination and retain the request ID so the actor's prior-input check at
  `crates/goat2-host-core/src/core/actor/handle.rs:480–499` can recognize a retry.
- Keep the existing Hub protocol. On the carry base, `crates/goat2-host-bot/src/bot/auto_hub/archive.rs:387–395`
  assigns a new thread ID and `archive/history.rs:401–402` creates a conversation without its
  original ceiling. Keep automation on the connector's owning host and exclude these threads
  from transfers. Only local, fresh human acceptance reopens the channel.
- A Gateway worker can be replaced during delivery. Let the channel supervisor track the
  delivery through acceptance and confirmation. Remove only the pin this attempt created
  on definite refusal. Keep accepted inputs pinned through failed confirmation or dedup writes.

## Verification

On the carry base with candidate tree `7dd99a20eeb16c4c2ccfbf1a3932adb9e58c28dc`,
`cargo test --locked -p goat2-host-channels` passed 564 tests, including the socket reconnect,
failed dedup write, same-thread delivery and reply to the original Discord channel.
`cargo clippy --locked -p goat2-host-channels --all-targets -- -D warnings`,
`cargo fmt --check`, `pnpm check:ratchets` and the diff discipline check passed.
`python3 scripts/check-layers.py --manifests` found zero violations across 80 crates.
`pnpm --filter @goat2/contracts test src/agentSurface/settingsAccess.test.ts` passed 14 tests.
The carry PR records final verification and independent review against the published commit.

NOT RUN: Live Discord network traffic and packaged desktop sign-in. The integration test
uses local Gateway and REST servers.
