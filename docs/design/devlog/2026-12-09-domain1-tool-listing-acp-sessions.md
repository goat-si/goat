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
  `TimedOut`. A cursor longer than 2,048 chars travels as a stored token (see Decisions).
- `session_pages.rs`: `SessionPageStore::begin` / `complete` (see Decisions).
- `crates/goat2-host-engines/src/engine/acp.rs` `RegistryAgentEngine::list_sessions(target, cwd,
  cursor)` with one `SessionPageStore` per instance and launch binding (see Decisions), using the instance's resolved launch.
- Red-first tests with a Python fake ACP agent (the `acp.rs` test pattern): one page with 300
  sessions -> 256 + continuation served without a second process, final page restores the agent
  cursor; an agent without `sessionCapabilities.list` -> `Unsupported` and the fake records no
  `session/list` request; `nextCursor: ""` preserved.

### Not in this PR

A `ClientFrame` command and the Settings UI for listing ACP sessions (see Decisions).

## Verification plan

`cargo test -p goat2-host-mcp`, `-p goat2-engine-acp`, `-p goat2-host-engines`, the
`goat2-host` MCP host tests, `cargo check` on changed crates and reverse dependents,
`cargo fmt --check`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`.


## Decisions

- A-gate round 1 (codex gpt-6.1-terra xhigh, task `thr_3d27fe9979150819e13e71f485db659e`): FAIL
  with two P1s, both taken:
  - P1: Unit 2 stops before a host command and client, so the ACP session list is not reachable
    from the app. No existing route can carry it without a new `ClientFrame`, which needs a shipped
    TypeScript sender in client files other open PRs own. This PR ships the engine and host-engines
    path and does not claim the map row closed; the row stays open for the command and client step.
  - P1: continuations were per engine, and one registry engine serves several instances. The store
    is now per instance and launch binding (`RegistryAgentEngine::session_pages`, keyed by
    instance, reset when `binding(settings, instance env, host env)` changes, removed by
    `clear_deleted_instance`), with a test that another instance and changed settings never read
    the old tokens.
- P2s taken: `SessionPageStore` is now `begin` (atomic: serve a stored slice or name the agent cursor
  to fetch) then `complete` (guard the cursor, slice); the async fetch runs between them without the
  lock. Agent cursors longer than 2,048 characters travel as a stored `goat-cursor-` token instead
  of being dropped.
- P2 accepted and stated: the listing is fixed per agent process (on the grant, like Code Mode);
  GOAT 1 reads the setting per `tools/list` and sends `list_changed`. GOAT 1 also lists outside
  clients the full set unless they ask for core and names the listing in `_meta`; GOAT 2 keeps
  outside clients and Remote MCP on core. Both are parity gaps left for a later slice.
- C-gate round 1 (same reviewer): FAIL with one P1, taken: each new store restarted its token
  counter, so a reset store or another instance could hand out the same token string and serve
  another instance's pages. Tokens now carry a random per-store id
  (`goat-sessions-<store>-<n>`); the host-engines test lists B's own page before presenting A's
  token, and lists again after A's settings change before presenting the old one. With the store id
  removed (mutation, reverted) that test FAILED. P2s taken: tokens a store let go (expired or
  evicted, last 256) answer `ContinuationExpired` instead of reaching the agent; the repeated
  cursor error no longer prints the agent's cursor. P2 not taken: the fake-child deadline rule
  covers tests that bound a fake child with the deadline under test; these tests never exercise the
  25 s production bound, they only run under it.

## Verification Proofs

- Unit 1 red: `cargo test -p goat2-host-mcp --lib tool_listing` before the listing change -> 1 failed
  (`goat_thread_read missing: ["goat_describe", "goat_call", "goat_screen_run"]`);
  `cargo test -p goat2-host-core --lib host_tokens_tests` before `issue_token` read the setting ->
  1 failed (`left: Core, right: Full`). Green after: 186 passed and 1 passed.
- Unit 2: `cargo test -p goat2-engine-acp --test session_list` -> 3 passed; with the capability gate
  disabled (mutation, reverted) -> `an_agent_without_session_list_is_never_asked` FAILED.
  `cargo test -p goat2-host-engines --lib listed_session_pages` -> 1 passed; with one shared store
  and no binding reset (mutation, reverted) -> FAILED. `session_pages` unit tests -> 5 passed.
- Merged `origin/goat2` at `7fc45fb11ca` (the base `a6b732cb144` failed `check:ratchets` on two
  #4605 orphan exports, removed upstream by #4620); one new `McpGrant` literal from the merge
  (`goat2-host-core/src/screen/browser_helper_host_tests.rs`) got the field.
- Merged head: `cargo check --workspace --all-targets --locked` clean; `cargo test` passed with 0
  failures in `goat2-engine-acp` (572 lib + integration tests incl. `session_list` 3),
  `goat2-host-engines` (140), `goat2-host-mcp` (186), `goat2-host-api` (27), `goat2-host-ports`
  (123), `goat2-host-core` (1475, 3 ignored), `goat2-host` `mcp::` (3), `artifacts_mcp` (10),
  `plan_children` (2); `cargo clippy` on the six changed crates `--all-targets -- -D warnings`
  exit 0; `cargo fmt --all --check` exit 0; `pnpm check:ratchets` exit 0; `node
  scripts/check-discipline.ts` 0 findings.
- NOT RUN: CI on the PR head (fast CI runs on push); a live packaged-app check of `full` listing
  with a real agent; a 50-run load proof (these tests do not arm a deadline on a fake child).

