# Channel connector isolation and Slack workspace reads

## C4 scope and acceptance

A reported channel reply used the desktop account's provider apps. This single
Plan, Audit, Build, Check, Done cycle restores scoped reads while keeping personal
apps out of channel sessions. This file tracks decisions and evidence. Stop at one
Ready PR after red-first tests, local gates and independent reviews with zero P0/P1.
Escalate a blocked safety gate or publication failure. No live customer data,
permission upgrades, cap changes, CI labels, screenshot waiver or merge.

## Source audit at 8f523c400096534288e457ebaee921024cff5273

- Inferred from code. The host clears external servers on vault denial in
  `crates/goat2-host-core/src/core/actor/permit.rs:853-889`. Linked Slack and
  local bots can retain vault access in `src/bot/capabilities.rs:401-446`.
  Neither mechanism disables provider-owned apps. Only strict MCP mode sets
  the Codex switches in `crates/goat2-engine-codex/src/protocol/client.rs:541-595`.
  GOAT 1 at 916b5ccc1b2 injected GOAT MCP in
  `apps/server/src/orchestration-v2/Adapters/CodexThreadRuntimeParams.ts:88-106`
  without this channel boundary.
- Managed events enter `crates/goat2-host-channels/src/unified_runtime.rs:2904-2947`,
  outside the socket targets and leases counted in
  `crates/goat2-host-slack/src/slack_runtime.rs:154-158`.
  `crates/goat2-host-mcp-dispatch/src/core/mcp_ops.rs:272-288` sees only that
  bridge. The catalog already names the reads in
  `crates/goat2-host-core/src/core/instructions_catalog.rs:265-271`.
  An explicit ID wins over lineage in `crates/goat2-host-channels/src/slack/tools.rs:404-415`.
  Unlinked callers can exit the trust walk before recording their workspace.
- `crates/goat2-host-channels/src/unified_manager_slack.rs:53-101` uses a managed
  token for ping. The unified view in `src/slack/manager_views.rs:225-280` omits
  read settings. `apps/web/src/settings/SlackWorkspacesPanel.tsx:128-146`
  renders generic cards while `SlackSettingsPage.tsx:810` controls only legacy settings.

## Implementation and checks

1. Derive an internal provider policy at the host launch boundary. Deny personal
   connectors through channel and bot ancestry (linked senders included), missing
   trust or denied personal vaults. Carry it through engine start, resume, fallback
   and session reuse. Keep normal desktop settings and GOAT tools. Disable Codex
   apps, connectors, plugins and ambient personal MCP separately from strict tool
   mode. Audit Claude cloud MCP, ACP including Antigravity, Cursor, OpenCode and
   SDK driver configuration. Isolate implicit personal sources or refuse unsafe
   restricted launches when a driver cannot enforce its boundary. Test owner
   and isolated launches plus restricted descendants and resumption.
2. In the channels crate and dispatch layer derive a unique binding from trusted
   accepted Slack input across ancestry, independent of account linkage. Reject
   mixed, missing, mismatched, stale and foreign targets before token access or
   candidate enumeration. Match enabled config, team, OAuth bundle and active
   local lease. Validate managed ingress hints too. Use the existing Slack native
   API and tool executor with scoped targets for managed reads. Keep BYOB transport
   and owner desktop selection. A shared conversation may list only its own
   channel. Preserve member opt-in, history allowlist, disclosure checks and
   owner-only search restrictions. Never use another workspace's token or
   redirect to a personal app on failure. Keep listing, dispatch and session
   guidance consistent. Present scoped IDs and workspace name as untrusted data.
   Use fake Slack HTTP with two connections to prove routing, missing opt-in
   guidance, rejection without I/O, token mismatch and disconnect.
3. Expose token-free per-connection opt-ins to the web card (additive optional
   field for older hosts). Save by explicit ID via set_tool_opt_ins without
   reconfiguring credentials. Show name, team ID, bot, mode and auth policy
   for managed and BYOB. Preserve verified BYOB names when available. Test
   both cards, independent saves, stale or failed responses and legacy hosts.
   Verify Light and Dark in real Chromium before and after with synthetic data.
4. Partition provider, managed transport and Web work by file after design review.
   Run affected Rust libraries and host tests, Clippy all targets with warnings
   denied, format and layer checks, Web unit and Chromium, catalog groups,
   typecheck, oxlint, ratchets, i18n, build and entry budget, discipline and
   diff checks. Review the exact SHA twice independently. Push once, verify the
   remote SHA and attach screenshots to the PR.

Disable the affected connection if containment is needed. Restart the host to
retire pre-fix sessions. Removing the optional display data leaves settings
readable by older clients. Do not roll back isolation while serving channels.

### Gate D-1 review boundaries

Keep GOAT MCP and scoped bot tools usable. Inspect driver-native configuration
and cloud sync separately from the host's resolved MCP list, including native
children. A deny decision follows the strictest ancestor, without changing the
meaning of other vault access. Validate a search user token against the selected
team before use. Treat linked shared channels as shared regardless of installer
identity. Unbound restricted callers get no workspace fallback. The settings
path must not save a user token through a socket restart on managed connections.
