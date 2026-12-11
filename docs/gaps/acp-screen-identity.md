# ACP screen approval identity

**Closed (P2-B, 2026-12-01).** Merged as goat2 `b11e692a69b` and fix-forward `82cd6595c29`. Live discovery proven at 13:12: in GOAT 2 (Dev) `d8077e1` an Antigravity thread discovered and called `goat_screen_run` and its cell completed (value 2). That thread ran in full access, so no approval card appeared; the approval-card identity check in a non-full-access thread is pending with the owner. Every approval the ACP driver raises now carries its target tool
(server, tool name, call id) or is refused (`crates/goat2-engine-acp/src/approval_identity.rs`). The
driver compares three sources for the call id: the permission request's `toolCall`, its own record of
the call's raw `tool_call` / `tool_call_update` updates (taken before a flavor rewrites them) and the
normalized tracked call. Contradictory sources, a call whose updates changed tools, a partial source
naming another server or tool, a missing call id, and any screen signal without a complete GOAT screen
identity, or a call routed to GOAT's server without a tool name, are refused: the agent gets its
decline option and the turn shows a warning. An approval no source routes to an MCP tool is ordinary,
shows no identity and is never a screen approval. A subagent's call is matched only against its own
session's record, never the root session's tracked call. An accept is checked again against the
record and refused if the call changed tools while the approval waited, or if its record was dropped
(the record keeps 256 calls per session). The MCP
bridge adds no source: agents ask permission before they send `tools/call`, which carries no ACP call
id.

Screen discovery is per driver (`EngineFactory::screen_approval_identity`, reported by
`AcpFlavor::screen_approval_identity`): Antigravity and Grok are on, each with a test that it lists
`goat_screen_run` over the stdio bridge and that its approval names the tool
(`crates/goat2-engine-acp/tests/screen_identity.rs`). fx is off (GOAT 1 records no fx MCP call or
permission shape). Registry agents are off (their MCP call shapes vary and none has a recorded GOAT tool
permission request); each can be enabled with a recorded shape and a test. Codex and Claude keep
discovery. The screen runtime itself is not yet attached.

**Native Cursor is on (2026-12-11).** `cursor-agent acp` reports an MCP call as a `tool_call` with
`kind: "other"`, `title: "<server>: <tool>"` and `rawInput: {providerIdentifier, toolName, args}`; its
`session/request_permission` repeats the `toolCallId` with only `title: "<name>: <tool>"`, `kind` and the
arguments as fenced JSON text in `content`, and offers `allow-once` / `allow-always` / `reject-once`.
The shapes come from the installed cursor-agent 2026.09.18's ACP server source
(`src/acp/tool-call-presentation.ts`, `src/acp/session-resources.ts` `formatOperation`); a live
signed-in run was not possible on the recording machine. The Cursor flavor rewrites the call's input into
the driver's marked MCP wrapper and reads the permission's argument text
(`crates/goat2-engine-cursor/src/mcp_identity.rs`), so the record names the server and tool and a
`goat_call` approval has its target. Without the rewrite another server's `goat_screen_run` opened an
approval card (RED in `crates/goat2-engine-cursor/tests/screen_identity.rs`, which also proves
discovery over the shipped stdio bridge code, the screen approval naming
`goat.goat_screen_run`, no `allow-always` for GOAT's screen tool or `goat_call`, and a named
ordinary approval for another server's tool).

The Pi SDK extension's browser and screen-code instructions follow MCP discovery of `goat_screen_run`. A synthetic MCP catalog test covers both capability states; a real Pi runtime test remains outstanding.

Approval text scrubbing covers host-held values only. The host has an exact-value registry and a typed registration seam for a future per-turn screen-token issuer; no issuer is wired yet. P3-V `SecretRequests` is currently standalone and is not connected to this host registry. Legacy references and files outside the host data directory are not inventoried or invalidated. The owner accepted that residual; it must not block approvals. The executable `standalone_p3v_value_is_an_explicit_approval_scrubbing_residual` test keeps this boundary visible.
