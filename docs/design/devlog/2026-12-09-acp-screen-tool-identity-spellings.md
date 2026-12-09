# 2026-12-09 ACP: approval identity reads every server spelling of goat_call and the screen tool

Class: C4 (approval identity security boundary). Base: 2804afd956 (goat2). Branch
`goat2_fix-acp-screen-tool-identity`.

## Reported failure

Antigravity (`gemini-4-neon`) child threads ended with "GOAT refused a tool approval ...: a screen
call whose identity is not GOAT's screen tool", the row shown as `goat_screen_run` titled from the
call's `title` argument (e.g. a `task.create` titled "A-Gate: ...").

Finding: every observed refusal ran on `goat2-v0.1.0-nightly.20261209.2` (df5d44d87b), which
predates #4773 (c05ee1f4a0). There a goat_call whose target did not resolve was classified as a
screen call, so `resolve` refused it with the screen reason and the normalizer relabelled it
`goat_screen_run` with its `title` as the row title. `nightly.20261209.3` and `20261210.1`
contain #4773; the origin confirmed zero such refusals after the host moved to `20261210.1`.

## Matrix on 2804afd956 (permission toolCall, CallRecords, projector after normalize_session_update)

| agy shape | before | after |
|---|---|---|
| proxy goat_screen_run / goat_run / goat_call screen.run or task.create (object or string Arguments, with `title`) | identified | same |
| eager `Run mcp_goat_goat_screen_run?` / `mcp_goat_goat_call` / `default_api:` titles | identified | same |
| proxy ToolName `surface.call` / `goat_surface_call` + path screen.run | **identified as plain goat call, no screen mark, code kept (fail open)** | screen approval, code redacted |
| same + path code.run | identified as plain goat call, code kept | Code Mode, source stripped |
| same, no path | identified | refused (unresolved goat_call) |
| proxy ToolName `screen.run`; goat_call path/name `goat_screen_run` | refused ("name different tools") | screen approval |
| ServerName `Goat` / `goat-thr_1` / `mcp_goat` + goat_screen_run | refused (screen reason) | same |
| foreign server + surface.call screen.run | identified (fail open) | refused |
| unknown qualified ToolName (`mcp_goat_goat_screen_run`, `mcp_goat_goat_call`) | refused | same (the server does not know these names) |

GOAT's MCP server runs a tool by catalog path, name or `goat_<path>`
(crates/goat2-host-mcp-catalog/src/lib.rs `entry`), and Antigravity's lazy `call_mcp_tool` passes
`ToolName` verbatim, so those three spellings reach the server.

## Change

- contracts `canonical_tool_token`: `surface.call` / `goat_surface_call` -> `goat_call`;
  `is_dispatcher_identity` and Code Mode's `is_dispatcher_id` accept the two exact names.
- engine-acp `mcp_call`: on GOAT's own `goat` server, `screen.run` -> `goat_screen_run`,
  `surface.call` / `goat_surface_call` -> `goat_call`.
- `claim_of`: goat_call target `goat_screen_run` -> `screen.run`.
- Not done (gate P3): a nested route whose path is `goat_surface_call`; the server refuses
  goat_call into goat_call, and it stays fail closed.

## Verification

- Red first: with crates/goat2-contracts/src and crates/goat2-engine-acp/src at 2804afd956,
  `tests/antigravity_proxy_identity.rs` (3 tests then) and contracts
  `the_servers_dispatcher_names_classify_like_goat_call` fail; the gate's P2 test
  (`..._to_code_run_are_code_mode_without_their_source`) failed before the `is_dispatcher_id` line.
- Gate (codex xai/grok-4.7 xhigh): PASS-WITH-FIXES, no P0/P1; P2 fixed here, P3 above.
- Final gate results are in the PR body for the pushed head.
