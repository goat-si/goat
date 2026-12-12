# Slack and Discord workspace tools for every bot conversation

Branch `goat/1fdf06b1`, base `origin/goat2` `f4a94725ecf`. Class C4 (agent tool contract, message sending,
access boundary).

## Problem

- The four connected Slack tools (`slack.reply`, `slack.thread_read`, `slack.react`, `slack.upload`) need the
  caller's thread to answer a Slack conversation, so a bot conversation in the GOAT app gets
  `slack_conversation_required`.
- No tool lists Slack conversations or sends to a channel or a person first.
- Member lookup, history and search are hidden until opted in, and history refuses any channel missing from a
  hand-kept allowlist, even for the owner.
- The recommended manifest lacks `users:read`, `im:read`, `im:write`, `mpim:read`, `mpim:history`, so older apps
  miss the scopes to look up people and open DMs.
- Discord has a connection, gateway and REST client but no agent tool.

## Access boundary (who calls decides, re-checked on every call)

The owner check is the host's existing lineage walk, `bot::capabilities::is_external_boundary`, run on every call. It
follows `parent`, local `launched_by`, `side_chat_of` and `forkedFrom`, and reports an external boundary for a missing
card (an outside MCP client token's `client:<id>` caller has none), a remote launch, a bot not created by the local
owner, any unlinked channel thread prefix, any Discord or Telegram conversation, and a Slack conversation that ever
accepted input from a Slack user who is not linked. It reads accepted inputs from the thread log, never the
last-inbound target, so a queued or refused message cannot change the decision.

| Caller | Current conversation tools | Other conversations: list, people, history, send |
|---|---|---|
| No external boundary (GOAT bot conversation, tasks and launches from it, Slack conversations with linked senders only) | unchanged | allowed; Slack/Discord permissions are the outer bound |
| External boundary (unlinked senders anywhere in the lineage, Discord/Telegram conversations and their children, outside MCP clients, remote launches) | unchanged | as before: Slack members and history need the opt-in (history only allowlisted channels); listing, sending and reading another thread are refused (`slack_owner_only`); every `discord.*` tool is refused (`discord_owner_only`) |

`slack.search` keeps its rule that results never reach a shared channel: it runs for an owner caller whose lineage
holds no Slack conversation, or whose nearest Slack conversation is a direct message.

A-Gate round 1 (independent, read-only) failed the first draft on three P1s, all fixed above: a child task or launch of
an external conversation would have counted as local; Discord and Telegram reuse a conversation thread across senders,
so their linked prefix proves nothing; the Slack target is overwritten on inbound before admission. P2s taken: Discord
sends keep `SendOutcome` (ambiguous answers report an unknown outcome, never a retry), the chosen connection's own
opt-ins, token and lease are checked at call time, and engine read-only lists are regenerated and checked.

Listing: every `slack.*` tool except search is listed while a Slack connection runs; search still needs its opt-in and a
saved user token. `discord.*` is listed while an enabled Discord connection has a bot token.

## Tools

- `slack.channels_list`: public and private channels, DMs and group DMs (`conversations.list`), filter by query and
  types; without `connectionId` every running connection, each row tagged with its connection.
- `slack.send`: `channelId` or `userId` (DM opened with `conversations.open`), optional `threadTs`, required
  `clientRequestId`; a bot name is posted as `username` or, without `chat:write.customize`, before the text.
- `slack.thread_read`: optional `channelId` + `threadTs` for any thread; without them, the current Slack thread.
- `slack.members_list`, `slack.user_lookup`, `slack.history` work from GOAT threads and owner conversations without
  opt-in or allowlist; `slack.search` also runs in GOAT threads (results never reach a shared channel there).
- `discord.channels_list` (guild text channels, active threads, known DMs), `discord.members_list` (search by name prefix),
  `discord.user_lookup`, `discord.history`, `discord.thread_read`, `discord.send` (channel, thread or DM via
  `POST /users/@me/channels`, optional reply), `discord.react`.
- Connection choice: explicit `connectionId`; else the caller's own Slack/Discord conversation's connection; else the only
  running connection; two or more running answer `slack_connection_ambiguous` / `discord_connection_ambiguous` with the
  candidates (id and workspace or server name).
- Everything read from Slack or Discord, channel names and topics included, comes back between
  `GOAT_UNTRUSTED_SLACK_DATA` / `GOAT_UNTRUSTED_DISCORD_DATA` markers the data cannot close.
- `missing_scope` answers `slack_missing_scope` naming the scope (Slack's `needed` field, else the tool's own list) and how
  to add it and reinstall the app. Discord 403 answers `discord_forbidden` naming the permission or privileged intent.

## Wiring

| Layer | Change |
|---|---|
| Core | `slack/tools.rs` caller context and connection choice; `slack_native/tools.rs` `slack/channels_list`, `slack/open_dm`; `web_api.rs` keeps `needed`; `discord/tools.rs` + REST reads and DM open |
| Contracts | `SlackToolTier` new paths and listing rule; `DiscordToolGate` |
| MCP / catalog | `slack.json` extended, new `discord.json`; `McpHost::discord_tool_gate` / `discord_tool`; router and describe hiding; codegen allowlists |
| Defaults / UI | `instructions_catalog.rs`; recommended manifest scopes (TS and Rust); web and phone opt-in copy (they now govern people in Slack) and an older-app scope notice |

## Progress

- P: done (this entry).
- A-Gate: two read-only rounds by an independent reviewer; all five P1s folded into the access boundary above.
- Build (base `origin/goat2` `2b9df92a404`):
  - Contracts: `slack_tools.rs` (new paths, listing rule, `external_refusal`, `SlackScopeReport`), `discord_tools.rs`,
    `ChannelConnectionConfig.scopeReport` and `SlackConnectionConfig.scopeReport`; TS and JSON Schema regenerated.
  - Owner rule: `bot::capabilities::workspace_tool_caller` runs the existing lineage walk with Slack senders checked
    against the owner's link (`slack::tools::lineage_sender_ok`); Discord and Telegram conversation threads fail closed.
  - Slack: `slack/tools.rs` (caller, connection choice, refusal hints), `slack/tools_exec.rs` (per-tool checks,
    disclosure check for external readers: the requester and everyone in the asking conversation must already be
    members of the channel read), helper methods `slack/channels_list`, `slack/open_dm`, `slack/join`,
    `slack/channel_info`, `slack/member_ids`, the `x-oauth-scopes` capture and `missing_scope` detail, and member
    names from a team cache, at most three `users.list` pages of 200 and 25 `users.info` calls (`partial: true` for
    the rest).
  - Discord: `discord/tools.rs` over the connections' shared REST client and rate limiter; sends reuse
    `SendOutcome` (ambiguous is an unknown outcome, never retried), long text is split with a partial receipt, and
    mentions ping only users written as `<@id>`.
  - One scope rule (`channel_scope.rs`) for Slack and Discord inbound routing and outbound sends.
  - MCP: `slack.json` (channels_list, send, join, wider thread_read/history/members), `discord.json` (7 tools),
    router and describe gates, codegen allowlists; the resident rule names the tools only while a platform is connected.
  - Settings: recommended manifest scopes, scope notice (unknown, required missing, feature missing, complete) on web and
    phone, Discord agent tools note, strings in every locale.

Verification on the working tree (macOS):

- `cargo test -p goat2-host-channels --lib` 232/232; `cargo test -p goat2-host-mcp` 258/258; `cargo test -p goat2-contracts`
  all pass; `cargo test -p goat2-host-core --lib -- instructions capabilities channels::slack mcp_ops catalog` 76/76;
  `cargo test -p goat2-host-bot --lib proactive` and `-p goat2-engine-claude --lib items` pass.
- `cargo clippy -D warnings --all-targets` on the seven touched crates, `cargo fmt --all -- --check`,
  `node scripts/mcp-catalog-codegen.ts --check`, `pnpm check:ratchets` (host-core-src-lines back under its baseline).
- Web 31 and phone 22 tests in the touched suites, web and phone typecheck, `pnpm check:i18n`; light and dark renders of
  the Slack scope notice and the Discord note looked at.

NOT RUN: a live Slack workspace or Discord server end to end; the full workspace test suite; Linux and Windows.

C-Gate (independent reviewer, two rounds): round 1 failed on one P1, a conversation whose own Slack workspace was down
fell through to another running workspace; it now answers `slack_connection_unavailable` and switching needs an explicit
`connectionId`. Round 1 P2s fixed the same round: the disclosure check needs a complete, well-formed member list; a
Discord partial receipt names the part that may have posted; Slack DM rows with unresolved names stay in filtered
lists, marked. Round 2 passed; its one P2 (the helper skipped malformed member entries) is fixed forward: a member page
with no array or a non-id entry reports the list as incomplete.

PR #5456. Fast TypeScript checks failed on `249d5d22645`: `host-core-src-lines` measured on the merge with the moved
`goat2` tip was 7 over its cap. The owner rule now runs in the dispatch crate over the existing lineage walk, and the
session rule is built where the session starts, so the change adds no host-core production line (merge measured at the
cap). Head `254695295ff`; `apps/mobile` is byte-identical to the simulator build, so its capture was uploaded again
for this head.
