# Slack workspace provenance and scoped operations

## C4 scope and acceptance

A reported channel reply used the desktop account's provider apps. This single
Plan, Audit, Build, Check, Done cycle restores scoped Slack reads and actions.
Revised owner direction keeps all provider connectors enabled under existing policy.
Attribution guidance does not prevent personal connector access. This file tracks decisions and evidence. Stop at one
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

1. Preserve provider launch, strict mode and desktop behavior. In the session
   channel rule and message context name the active GOAT Slack connection,
   team, channel and workspace display name from trusted routing metadata.
   Escape untrusted names. Require GOAT slack.* first for this workspace,
   explicit separate Codex personal connector attribution on every reference
   or use, and no substitution on error. Verify channel and desktop prompts.
2. Derive a unique binding from accepted Slack input across ancestry, independent
   of account linkage. Reject mixed, missing, mismatched, stale and foreign
   targets before candidate enumeration or tool I/O. Reject conflicting ingress
   hints and verify enabled config, OAuth bundle team, connection and local
   active lease. Use existing native Slack API with the same executor as BYOB
   in goat2-host-channels. Include both transports in MCP listing, dispatch
   and instructions. Route by explicit ID only for unbound owner desktop calls,
   preserving single-workspace selection and multi-workspace discovery.
   Bind reply, reaction and upload to the active conversation. Keep upload
   guards and require owner authorization for send and join. Shared channels
   can see their own channel without enumerating private conversations.
   Expose slack.read as an alias of slack.thread_read. Keep user lookup,
   members, history, disclosure and owner-only search gates. Verify the
   search user token belongs to the target team. Surface actionable missing
   scope, opt-in and token errors. Test two workspaces with fake HTTP, reads
   and writes, denied calls without traffic, expired leases and mismatches.
3. Expose token-free per-connection opt-ins to the web card (additive optional
   field for older hosts). Save by explicit ID via set_tool_opt_ins without
   reconfiguring credentials. Show name, team ID, bot, mode and auth policy
   for managed and BYOB. Preserve verified BYOB names when available. Test
   both cards, independent saves, stale or failed responses and legacy hosts.
   Verify Light and Dark in real Chromium before and after with synthetic data.
4. Partition dispatch, managed transport and Web work by file after design review.
   Run affected Rust libraries and host tests, Clippy all targets with warnings
   denied, format and layer checks, Web unit and Chromium, catalog groups,
   typecheck, oxlint, ratchets, i18n, build and entry budget, discipline and
   diff checks. Review the exact SHA twice independently. Push once, verify the
   remote SHA and attach screenshots to the PR.

Disable the affected connection for containment. Removing the optional display
data leaves settings readable by older clients. No OAuth credential migration.
A managed settings update must never restart a Socket Mode connection.

### Decision record

The initial provider-isolation proposal was superseded before production
edits. The owner requested clear source disclosure while retaining Codex
connectors. This replaces the earlier launch-policy test with provenance
regressions. Discord and Telegram transport changes belong to a separate lane.

### Additional denial cases after the first audit

- Require private source visibility before relying on audience membership
  for cross-channel reads. A public channel with matching member sets still
  fails. A DM keeps the requester check. Test in the common executor.
- Reject cross-team OAuth reauthorization before replacing secrets, including
  stale forms and same-ID races. Bind card saves to the displayed team. Test
  that old grants, tokens and opt-ins remain tied to the original team.
- Persist opt-ins under the settings lock before publishing. Inject storage
  failure and verify the opt-in remains off in memory and on reopen.
- The original design review found these three P1 issues. They apply to the
  revised scope as well. A read-only provider audit found launch and reuse
  paths that could carry personal connectors. They stay unchanged as directed.

Shared-channel audience rules always override owner linkage, including a
linked installer. Reclassify shared Slack callers before dispatch on both
transports. Verify a linked installer cannot read private content into a
public channel via slack.read, slack.thread_read, history or members.
Only owner desktop and proven owner DMs have owner workspace privileges.

Fence every managed network attempt, even without a limiter. Recheck lease,
enabled state and grant identity during rate-limit retries, after obtaining
an upload ticket, before raw file bytes and before completion. Exercise
lease loss on retry and between upload ticket and transfer in fake HTTP.

## Build and verification record

- Design gates passed at ed35d98bfc89 and f2bf555c63c2 with zero P0/P1.
  The source audit and revised direction above replace the original launch
  policy proposal. Provider app toggles and desktop defaults are unchanged.
- Implementation 30fed5d0647e adds a caller-aware MCP gate and the common
  executor for both transports. The bridge now uses the verified team key
  for new authorizations. Legacy slack-oauth events resolve only to the
  matching per-team installation. Re-authorize after bridge rollout for
  channels:join and users:read.email. Search still requires a user token
  from that team and an owner-only audience.
- Before the fixes, targeted Rust failures covered a foreign workspace
  override, shared disclosure, wrong-team search, revocation and persistence.
  Both new card cases failed in ChannelsSettingsPage.test.tsx. The OAuth
  callback test returned the generic hint in place of the team key.
- During integration, the focused Slack tool run passed 32 tests. Bridge
  Vitest passed 53, and the settings and catalog run passed 125. Chromium
  Light and Dark used synthetic workspaces. The Web build and entry check
  passed with 1,423,591 gzip bytes. The ratchets measured 91,484 host-core
  lines and 15,124 resident prompt bytes. The separate check-web-flat.mjs
  reported three baseline files in apps/web/src/settings/connectors that
  lack Tailwind coverage. Those files and scanner inputs are unchanged.
- The final PR verification section records the exact-head gate results.
  NOT RUN: live Slack calls, deployment, release or merge. Use fake Slack
  HTTP and isolated host data for repeatable evidence.

## Independent review follow-up

Both reviews of 12eeb26d289b found the missing root on a top-level mention.
One also flagged revocation of disabled installations, the other stale
permissions and current sender and channel admission. The first regression
run returned no root and retained a revoked grant. The routing test posted
through a removed channel. Three Web assertions reproduced the missing
previous settings on save.

- Save the canonical reply address and reconstruct the root for old records.
  GOAT 1 at 916b5ccc1b2 did this in
  `apps/server/src/channels/slack/slackEventMapping.ts:280,314-325`.
  Admitted root messages now exercise the Socket Mode and managed executors.
- Match revocation to the installation even while disabled. Recheck the
  team under the credential lock and require fresh authorization on reconnect.
- Compare a card's prior opt-ins under the same lock that persists the update.
  Reject a stale card and retain legacy teamless writes for old clients.
  Only show missing feature scopes the managed authorization can request.
- Reapply the Slack authorization guard to stored targets on discovery and
  execution, and inside managed retries. The focused channel harness passed
  295 tests and the two changed Web suites passed 31 tests.

At 88b3785ab905 the reviewers confirmed the original blockers were addressed.
The follow-up exposed a lost revocation on credential-store read errors,
invalid command thread roots and an optional-property type error. Three
regressions failed before correction and the adapter reproduced TS2345.
The handler now withholds acknowledgment on credential failure. A slash
command can post without a message root but cannot implicitly read channel
history. The Web adapter rejects partial save guards. The isolated channel
harness passed 297 tests and both Web suites passed 31 after correction.

The adapter and server now both reject incomplete card guards. At
01c1d654c504 the host still accepted a previous snapshot without a team.
The regression reproduced that write. Only the legacy form with neither
field and the complete card form with an explicit connection can save.
