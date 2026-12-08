# Domain 1 P1: agent tool listing setting and ACP `session/list`

## Goal

Close two P1 rows of [the Domain 1 unwired map](./2026-12-08-domain1-unwired-map.md):

1. `HostSettings.agent_tool_listing` is saved but never read: MCP `tools/list` always lists the
   `core` entries (`crates/goat2-host-mcp/src/mcp/listing.rs:8`).
2. `SessionPageStore::list_at` (`crates/goat2-engine-acp/src/registry/session_pages.rs:286`) has
   no caller, and no code sends ACP `session/list` to an agent.

Baseline: `origin/goat2` at `a6b732cb144e98f679eea5cffd82806f5c980063`. Branch
`goat2_domain1_tool_listing_acp_sessions`. Off limits (open PRs): `actor.rs`, `permit.rs`,
`mcp_ops.rs`, `host_open.rs`, `card.rs`, `apps/web/src/host/client/*`.

## Plan

### Unit 1: agent tool listing (C3, keyed MCP surface)

GOAT 1 reference: `apps/server/src/mcp/toolListing.ts:42-88` at `98ff572b9c2`. Agents GOAT runs get
the listing the settings name; `full` lists every tool the caller may use; `core` entries keep
`anthropic/alwaysLoad`, the rest do not; unlisted tools stay callable by name.

- `crates/goat2-host-api/src/api/mcp_args.rs`: `McpGrant.agent_tool_listing: AgentToolListing`.
  Outside clients (`McpGrant::outside_client`) keep `Core`, as GOAT 2 lists them today.
- `crates/goat2-host-core/src/core/host_tokens.rs` `issue_token`: read
  `inner.settings.get().agent_tool_listing` into the grant. The listing is fixed per agent process,
  like the Code Mode exposure (`resolve_code_mode_exposed` freezes per grant); a change applies to
  the next process. `mcp_ops.rs` (the `McpHost` impl) is not touched.
- `crates/goat2-host-mcp/src/mcp/listing.rs`: `listed_tools(entries, listing, available)`:
  `Core`/`CoreEval` list `listing == "core"`; `Full` also lists every entry with no listing tier
  that is available (`describe::Switches`: bot proposals and artifacts switches; worker-only
  `thread.report_result` when the caller resolves). The `screen`/`code_mode` gated entries keep
  their gates in `server_handler.rs`. GOAT 2's registry has no `goat_eval` entry, so `CoreEval`
  lists the same tools as `Core` (stated in a comment and a test).
- `server_handler.rs` `list_tools`: pass the grant's listing (no grant: `Core`); Remote MCP's
  `tools/list` (`remote_mcp_policy.rs:300`) keeps `Core`.
- Red-first tests (`goat2-host-mcp`): `tools/list` over HTTP with a grant whose listing is `full`
  lists `goat_thread_read` etc. without `alwaysLoad`, `core` lists only the core pair, bot proposal
  tools disappear when the switch is off. Host test (`goat2-host` `mcp/host_tests.rs` style):
  `UpdateSettings{agent_tool_listing: Full}` then `issue_token` -> `grant(token).agent_tool_listing == Full`.

### Unit 2: ACP `session/list` (C3)

GOAT 1 reference: `packages/provider-acp-registry/src/server/probeManagement.ts:183-260`
(`listAcpRegistrySessions`: initialize-only process, `session/list` with `cwd` and `cursor`,
capabilities from `initialize`).

- `crates/goat2-engine-acp/src/sign_in.rs`: `SignInAction::ListSessions { cwd, cursor }`,
  outcomes `SessionsListed { initialize, page }` and `SessionListUnsupported`.
- `crates/goat2-engine-acp/src/engine/factory_handshake.rs` `sign_in_step`: when
  `/agentCapabilities/sessionCapabilities/list` is absent or null, finish with
  `SessionListUnsupported` without asking the agent; else send `session/list`.
- New `crates/goat2-engine-acp/src/registry/session_list.rs` `list_sessions(factory, target, cwd,
  cursor, store)`: a cursor the store holds is served from the store without a process; otherwise
  one initialize-only process answers, `parse_list_sessions_page` reads it with `can_load` /
  `can_resume` / `can_delete` from `initialize`, and `SessionPageStore::list_at` slices it. Errors:
  `Unsupported` (honest refusal, no request sent), `Page(SessionPageError)`, `Agent(String)`,
  `TimedOut`. A cursor longer than 2,048 chars sets `truncated: Some(true)` with no `nextCursor`.
- `session_pages.rs`: `SessionPageStore::holds(token)`.
- `crates/goat2-host-engines/src/engine/acp.rs` `RegistryAgentEngine::list_sessions(target, cwd,
  cursor)` with one `SessionPageStore` per engine, using the instance's resolved launch.
- Red-first tests with a Python fake ACP agent (the `acp.rs` test pattern): one page with 300
  sessions -> 256 + continuation served without a second process, final page restores the agent
  cursor; an agent without `sessionCapabilities.list` -> `Unsupported` and the fake records no
  `session/list` request; `nextCursor: ""` preserved.

### Not in this PR

A `ClientFrame` command and the Settings UI for listing ACP sessions: a new `ClientFrame` needs a
shipped TypeScript use (`device-action-and-frame-parity` seam ratchet) and the client files are
owned by open PRs. The host-engines method is the entry point that command will call.

## Verification plan

`cargo test -p goat2-host-mcp`, `-p goat2-engine-acp`, `-p goat2-host-engines`, the
`goat2-host` MCP host tests, `cargo check` on changed crates and reverse dependents,
`cargo fmt --check`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`.

