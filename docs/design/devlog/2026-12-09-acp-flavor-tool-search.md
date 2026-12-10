# ACP flavor separation: tool-search hint and text generation prompt (2026-12-09)

Lane: Part 2 `AcpFlavor` separation and `goat2-parity` local provider coverage. Base: `origin/goat2` `bc9ea28a25`.

## Audit on the base

- **Confirmed bug.** `crates/goat2-engine-acp/src/engine/launch.rs` `with_acp_tool_fallback` took no flavor input, so
  every ACP session with GOAT MCP and orchestration instructions got "With tool search (Grok), `search_tool` finds
  `goat_describe` and `goat_call`." Antigravity, fx and registry agents have no `search_tool`. GOAT 1 did the same
  (`packages/v1/provider-core/src/server/orchestrationInstructions.ts:60`, one constant for every ACP agent); GOAT 2
  differs on purpose here. Follow-up recorded in `2026-12-09-m1m2-describe-paths-cap.md`.
- **Name-based prompt routing.** `crates/goat2-engine-acp/src/text_generation.rs` chose the Antigravity text
  generation wrapper with `flavor().driver() == "antigravity"`. Behaviour was right; the choice belongs to the flavor.
  `probe.rs` also matches `"antigravity"` by name, but that picks a probe path, not prompt text, and stays.
- **Parity coverage.** `crates/goat2-parity` replays Codex only: `scenario.rs` `Engine` has one variant (`Codex`),
  the 21 of 24 scenarios that run an engine turn all use it, and the GOAT 2 runner starts the host with `GOAT2_ENGINE=codex` and `fake_codex.rs`. The
  P2-D row (`docs/lanes/PART2.md:44`: per provider one turn, stop, approval, question, resume, subagent) has no
  ACP provider coverage. Not fixed in this slice; plan below.

## Change

- `AcpFlavor::tool_search()` (default false, Grok true) and `AcpFlavor::text_generation_prompt()` (default
  unchanged, Antigravity wraps) in `crates/goat2-engine-acp/src/flavor.rs`.
- `launch.rs` `acp_tool_hint`: the `search_tool` sentence only with tool search, the `$GOAT_ACP_MCP_CALL` bridge
  sentence (`GOAT_ACP_BRIDGE_CALL_HINT`, exported) only with the bridge, both joined equal `GOAT_ACP_TOOL_FALLBACK`,
  nothing when neither holds. `factory_handshake.rs` passes `flavor.tool_search()`.
- `text_generation.rs` calls `flavor().text_generation_prompt(..)`.
- `crates/goat2-host-core/src`, `crates/goat2-engine-api` and `HostSettings` untouched.

## Verification

- Red first: `acp_tool_fallback_hint_and_env_follow_active_mcp_session` (`tests/engine.rs`) with the new "no
  `search_tool` for an agent without tool search" assertion failed on the base (system prompt carried the Grok
  sentence), passes after the fix.
- New unit test `agents::tests::tool_search_and_text_generation_prompt_belong_to_their_flavor` (Grok, Antigravity,
  fx, registry); `protocol_v2_tests::acp_tool_fallback_hint_appends_only_when_mcp_and_orchestration_are_active`
  covers all four tool-search/bridge combinations; `tests/grok.rs`
  `grok_session_receives_search_tool_and_acp_mcp_call_fallback_hint` still proves Grok gets both sentences.
- Review: Codex gpt-6.1-terra xhigh on cc-03, one round on `a739048732`: no P0/P1. P2 (one present sentence
  suppressed the other in dedupe) fixed in the next commit: each sentence is deduplicated on its own, with tests for
  both crossings. The wrapper test now pins the exact Antigravity string.
- `cargo test -p goat2-parity`: unit, wire, scenario and validate tests pass; `tests/goat2_runner.rs` fails 2-4 of 6
  with "the host has threads the scenario does not name" (an extra thread the host creates). It fails the same way
  with `crates/goat2-engine-acp` reset to `origin/goat2` `bc9ea28a25`, so it predates this slice and is not fixed
  here.

## Parity plan for ACP providers (next slice)

1. `scenario.rs`: add `Engine::Acp { flavor }` and an ACP transcript format (the GOAT 1 `acp-replay-agent.ts`
   entries: `emit_inbound`, `expect_outbound`, `runtime_exit`).
2. A Rust replay agent binary in `goat2-parity` (like `fake_codex.rs`) that serves those entries over stdio ACP.
3. GOAT 2 runner: start the host with an ACP provider instance whose launch override points at the replay agent
   (scratch data home, scrubbed env).
4. Transcripts per provider for the six P2-D scenarios, scrubbed, with provenance; the v1 runner side drives
   `provider-acp` with the same transcript. Recording needs a person with signed-in Grok/Antigravity CLIs; no live
   paid calls run in CI.

2026-12-10: steps 1-3 landed for fx (written sessions, three scenarios):
[2026-12-10-goat2-parity-acp-replay.md](./2026-12-10-goat2-parity-acp-replay.md).
