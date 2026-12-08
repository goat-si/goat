# Domain 1 unwired seams: engine crates and goat2-contracts

## Goal

Map every seam in the provider engine crates and `goat2-contracts` where a capability is
implemented but its wiring up or down is cut, so it is unreachable in the live host and app. Then
ship the highest-impact P1 fix that touches no other lane's files (Cycle 1).

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `d61e5c523a` (2026-12-08). Domain 1 covers `crates/goat2-engine-acp`
(Grok, fx, Antigravity and ACP registry agents), `goat2-engine-sdk` (Cursor, Muse, Pi, OmO,
OpenCode), `goat2-engine-codex`, `goat2-engine-claude`, `goat2-engine-api`,
`goat2-host-engines`, `goat2-acp-mcp-bridge` and `goat2-contracts`.

Four read-only audits ran on the baseline (reported; each row was then spot-checked with `rg` in
this thread unless marked "reported"):

- Contracts RPC and frames (gpt-6-luna): 276 `ClientFrame` and 69 `HostFrame` variants traced;
  no confirmed cut.
- Codex, Claude, engine API and SDK (gpt-6-luna): no confirmed cut. Native fork is a documented
  Part 1 gap (`crates/goat2-engine-codex/src/capabilities.rs:6`) with a portable fallback.
- Engine ACP (grok-4.7): rows below.
- Contracts settings, events and capabilities (grok-4.7): rows below. All 19 `LogEvent` variants
  are appended and folded.

| Crate | path:line (at d61e5c523a) | Cut layer | Sev | Next PR unit | Status |
|---|---|---|---|---|---|
| goat2-engine-acp | `src/agents/fx_skills.rs:384` `discover_fx_skills` | engine discovery -> `probe_workspace` (factory never overrides it) -> host workspace refresh -> `$` picker | P1 | Cycle 1 (this entry) | fixed on branch |
| goat2-host-mcp | `src/mcp/listing.rs:8` `listed_tools` filters `core` only; `HostSettings.agent_tool_listing` (`goat2-contracts/src/settings.rs:225`) is saved but never read | setting -> MCP `tools/list` | P1 | read the setting in `list_tools`: `full` lists every tool the caller may use, gates kept (S; keyed MCP: full review) | fixed on branch `goat2_domain1_tool_listing_acp_sessions` (outside clients and live reload: parity gaps, see its devlog) |
| goat2-host-core | `HostSettings.snooze_limited_threads` / `auto_resume_limited_threads` (`settings.rs:270`, `:274`) saved only (`core/commands/execute_8_9_14.rs:371`, `:374`) | setting -> usage-limit handling (no producer) | P1 | one PR in `provider_wait` + `thread_actions/timers.rs`, not `actor.rs` (M) | open |
| goat2-engine-acp | `src/probe_grok.rs:461` `skills: None`; `agents/grok_skills.rs:126` used only for send-time rewrite | engine discovery -> `$` picker | P2 | Grok `workspace_skills` via `grok inspect --json` with the instance launch env (S-M) | open |
| goat2-engine-acp | `src/registry/session_pages.rs:286` `SessionPageStore::list_at` | ACP `session/list` -> host command -> client | P1 (reported) | registry session import/resume list (L) | engine path on branch `goat2_domain1_tool_listing_acp_sessions` (`RegistryAgentEngine::list_sessions`); host command and client open |
| goat2-engine-acp | `src/probe_models.rs:595` `apply_live_configuration`; `registry/coordinator.rs:266`, `:282` | live registry model/effort -> provider row | P2 (reported) | publish live config into provider state (M) | open |
| goat2-engine-acp | `src/registry/catalog.rs:782` `uninstall_managed_binary` | instance delete (`goat2-host-engines/src/engine/acp.rs:1315`) -> binary cleanup | P2 (reported) | call it from `clear_deleted_instance` (S) | open |
| goat2-engine-acp | `src/registry/index.rs:86` `official_icon_url` | registry search icon fallback | P2 (reported) | use it in search results (S) | open |
| goat2-engine-acp | `src/capabilities.rs:119` `can_fork_thread = init.session_fork` with no `fork` | capability flag -> handler | P2 (reported) | native ACP fork or stop advertising (L) | open |
| goat2-host-engines | `src/engine/acp.rs:1383` registry `supports_plan_mode` true, ignored by `providers/launch.rs:366` | capability -> plan toggle | P2 (reported) | plan mode for ACP end to end (M) | open |
| goat2-engine-codex/claude | trait default `EngineFactory::fork` (`goat2-engine-api/src/lib.rs:1217`) | host native fork -> engine | P2 | Codex `thread/fork` (M-L) | open, documented gap |
| goat2-host-worktree / host-core | `worktree/prepare.rs:561`, `mcp/part5_ops.rs:1185` ignore `new_worktrees_start_from_origin` when the request omits it | setting -> worktree default | P2 (reported) | read the setting in both (S) | open |
| apps (any) | `HostSettings.automatic_git_fetch_interval` (`settings.rs:365`) read by host, no Settings control | UI -> setting | P2 (reported) | Settings row (S) | open |

## Decisions

- Cycle 1 picks the fx skills seam: P1, small, and it touches only `goat2-engine-acp` files that no
  open branch changes and no other lane owns. The agent tool listing row is also P1 S, but keyed MCP
  needs a full independent review, so it is the next unit.
- A-Gate round 1 (gpt-6.1-terra xhigh): PASS, no P0/P1. Taken from its P2s: a blank HOME in the
  instance launch environment means fx reads no skills (no fallback to the host HOME), with a test.
  Left: discovery keeps running in `spawn_blocking` after the host's `PROBE_DEADLINE`; it walks a
  fixed set of skill roots one level deep, so it is bounded by those folders' entry counts.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_all_crates_unwired_cycle1` | Domain 1 unwired lane | fx skills through `AcpEngineFactory::probe_workspace` | see PR (2026-12-08) |

## Verification Proofs

- Red first: `cargo test -p goat2-engine-acp --test fx_workspace_skills` before the fix -> 3 fx tests
  failed with `Unsupported("probe_workspace")`, the Grok test passed.
- After the fix: same command -> 4 passed.
- Crate suite, clippy and fmt: recorded in the PR body for the exact head.

## Open Gaps

The open rows of the map, in order: agent tool listing (P1), usage-limit snooze/resume (P1), ACP
session list (P1, reported), then the P2 rows.
