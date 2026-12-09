# 2026-12-09 ACP: unresolved goat_call identity (agy 1.5.27 lazy call_mcp_tool)

Class: C4 (approval identity security boundary). Base: origin/goat2 @ e27d98f8899.

## Problem

agy 1.5.27 loads GOAT MCP tools lazily through `call_mcp_tool(ServerName, ToolName, Arguments)`
(schema in the binary: `Arguments encoding/json/jsontext.Value`, so an object or any JSON value,
including a JSON string). Live (thr_d3860cfa..., child thr_26b6c373...): a `goat_call` whose
`Arguments` had no `path` (`{"limit":15,"threadId":"..."}`) was refused with
"a screen call whose identity is not GOAT's screen tool" and rendered as a failed `goat_screen_run`.

Root cause chain (all on origin/goat2):
1. `goat2_contracts::is_screen_tool_call` (crates/goat2-contracts/src/turn_item.rs:1185-1347) returns
   true for every dispatcher whose target does not resolve (fail closed for redaction): no path,
   conflicting spellings/args, missing wrapper args, nested routing conflicts.
2. `ToolState::merge` (crates/goat2-engine-acp/src/items/mod.rs:180-227) latches `is_screen` from it;
   `tool_body` (items/body.rs:22-71) then emits `goat_screen_run` / "Screen tool";
   `antigravity_protocol::normalize_session_update` (agents/antigravity_protocol.rs:839-882) rewrites
   the update to `goat_screen_run` with `{path:"screen.run"}`; `TurnItem::redact_screen_tool`
   (turn_item.rs:956-1013, run again by the host) relabels to "Screen tool".
3. `approval_identity::claim_of` (approval_identity.rs:279-336) sets `claim.screen` from the same
   classifier, so `resolve` (:494-567) identifies (goat, goat_call, None) and refuses with the screen
   reason.

Audit findings beyond the reported shape:
- A1 String `Arguments` (`"{\"path\":\"thread.read\"}"`): `mcp_tool::mcp_call` (mcp_tool.rs:376-385)
  drops non-object `Arguments` and falls back to the whole wrapper; contracts wrapper arg selection
  (turn_item.rs:1315-1323, 1560-1570) treats the string as an unresolvable target. A valid goat_call /
  goat_run sent with string Arguments is refused (screen) or misclassified.
- A2 Partial update before `Arguments` (`{ServerName:"goat",ToolName:"goat_call"}` then the full input):
  `is_screen` latches on the first update (sticky), and `CallRecords` keeps the first full identity
  (goat, goat_call, None), so the resolved later update is a "conflict" -> false refusal.
- A3 Genuine `call_mcp_tool` to goat_screen_run / goat_run / goat_call+path (object Arguments) already
  resolve correctly (covered by engine.rs approvals_show_the_tool_identity and contracts tests); keep.

## Design (round 2, after plan audit round 1 FAIL)

Round 1 audit (codex gpt-6.1-terra xhigh) found four P1s in loosening steps: non-transitive
unresolved/resolved compatibility, missing vs conflicting both called unresolved, string JSON parsing
(duplicate keys, alias selection) and dropping the latch. Round 2 removes every loosening.

Rule: **no approval decision changes.** Every call refused on origin/goat2 stays refused and every
call identified stays identified with the same identity; every payload redacted stays redacted. Only
the refusal reason text and the item label for an unresolved goat_call change. Where this PR adds a
refusal it is a tightening (a tracked unresolved goat_call is no longer rewritten into a fake
`goat_screen_run` that could agree with a screen permission).

1. contracts (turn_item.rs): private `screen_class -> {No, Screen, Unresolved}`;
   `is_screen_tool_call` = class != No (identical answers); new `is_unresolved_goat_call` = Unresolved
   (a confirmed GOAT dispatcher whose target does not resolve: no target, conflicting identities or
   servers at any level, missing/disagreeing wrapper args). `redact_screen_tool` keeps the same drops
   (input, output, output_omitted, summary, meta) but names it `goat_call` /
   `UNRESOLVED_GOAT_CALL_TITLE` = "goat_call (unresolved target)". Idempotent.
2. ACP ToolState: new **latched** `is_unresolved_goat_call` set wherever `is_screen` used to be set by
   an unresolved class (old `is_screen` == new `is_screen || is_unresolved_goat_call`). tool_body:
   screen first (unchanged), else unresolved -> fully redacted `goat_call` body. Projector title and
   subagent label use the honest title.
3. antigravity normalize: an unresolved update is rewritten to name/title `goat_call` with rawInput
   reduced to the routing strings that were present (Arguments dropped), never `goat_screen_run`.
4. approval_identity: `Claim.unresolved` beside `screen` (old `screen` == `screen || unresolved`);
   record latches both. Every decision in `resolve` / `contradicts` / shared_requests uses
   `screen || unresolved` exactly where it used `screen`; only the reason picks
   UNRESOLVED_GOAT_CALL_REASON when no claim is a definite screen claim. No compatibility rule, no
   record upgrade, no authoritative-source rule.
5. host-ports cell_recover: an unresolved goat_call is never a recovery target for screen metadata.
6. String `Arguments` (A1) and ServerName/ToolName-before-Arguments (A2) stay refused, now with the
   honest reason. Lifting them needs wire evidence from agy 1.5.27 (coordinator analysis pending) and
   a strict parser (duplicate-key rejection, size bound before parse, alias agreement); out of scope.

## Verification (red first)

- contracts unit: unresolved shapes (missing path, string Arguments that does not parse, conflicting
  spellings, ServerName/ToolName without Arguments) -> is_screen_tool_call true AND
  is_unresolved_goat_call true; screen.run (object and string Arguments) -> Screen, not unresolved;
  thread.read string Arguments -> not screen; redact_screen_tool honest label + input/output dropped.
- acp unit (approval_identity): live shape -> Refused(UNRESOLVED_GOAT_CALL_REASON), never Ordinary/
  Identified; partial-then-full stays refused (record latches unresolved, see 10); strict string
  Arguments goat_call thread.read / screen.run -> correct identity; repeated-key or invalid string ->
  refused.
- acp unit (antigravity normalize + ToolState): unresolved never becomes goat_screen_run; Arguments
  stripped.
- acp engine test: agy call_mcp_tool missing path -> one refusal notice with the goat_call reason,
  no "screen call" text, tool item tool_name goat_call (never goat_screen_run); valid shapes approve.
- Gates: cargo fmt --check; cargo clippy -p goat2-contracts -p goat2-engine-acp --all-targets -D warnings;
  cargo test -p goat2-contracts -p goat2-engine-acp; cargo test -p goat2-engine-claude (redaction
  label table); pnpm check:ratchets; node scripts/check-discipline.ts origin/goat2 HEAD.


## Round 3 additions (coordinator wire-shape analysis, 2026-12-09)

Observed ACP shape of agy's lazy proxy: `name: "call_mcp_tool"`, `kind: "execute"`,
`title: "MCP Tool <ToolName>"`, `rawInput: {ServerName, ToolName, Arguments}`.

7. Eager GOAT schemas: Antigravity `session_meta` (agents/antigravity.rs) adds
   `_meta.antigravity.eagerMcpServers: ["goat"]` on every session open, so models see goat_call's
   schema (the reason they dropped `path`). Older agy ignores the key. The per-server
   `forceAllToolsEager` on `mcpServers[]` is not sent (the session key covers GOAT's server and
   keeps the shared `mcpServers` entry identical for every agent).
8. `kind: "execute"` proxy: `normalize_session_update` now classifies an update whose rawInput has
   string `ServerName` + `ToolName` and no shell command field even under `execute` (shell commands
   stay excluded). `normalize_tool_command` no longer rewrites such a proxy (or a call already
   renamed `goat_screen_run` / `goat_run` / `goat_call` / `call_mcp_tool`) to `failed` from a
   `code`/`exitCode` field in its MCP result. Limit: a bare result update with neither rawInput nor
   name is still judged per update, as before.
9. String `Arguments`, strictly: `goat2_contracts::parse_string_arguments` decodes a JSON-string
   `Arguments` only when it is at most 256 KiB (checked before parsing), exactly one JSON object,
   and has no repeated key at any depth; wrapper aliases must agree after decoding (contracts) and
   `mcp_call` routes a present-but-invalid `Arguments` nowhere (Null), never to the wrapper's own
   fields. Anything else stays an unresolved goat_call (refused, honest).
10. Not done: unresolved->resolved record upgrade for ServerName/ToolName-before-Arguments updates.
    Round 1 audit found it unsafe (non-transitive agreement, missing vs conflicting), and the
    observed agy shape carries Arguments in the same update. Such a sequence stays refused, named
    honestly.

## Proof (fresh runs on a2ba749c465)

- cargo test -p goat2-contracts: all suites ok (tests/unresolved_goat_call.rs 4 passed).
- cargo test -p goat2-engine-acp: lib 583 passed, every integration suite ok, exit 0.
- Red first: with crates/goat2-contracts/src and crates/goat2-engine-acp/src reset to origin/goat2,
  `cargo test -p goat2-engine-acp --test engine agy_lazy_goat_call` fails with the live notice
  "... a screen call whose identity is not GOAT's screen tool.", and `--test antigravity
  run_workflow_disabled` fails (no eagerMcpServers). The contracts tests do not compile there (new API).

## Round 2 audit (FAIL) fixes

- P1 split aliases (`Arguments` code.run vs `arguments` thread.read): `resolve` now refuses any
  unresolved claim before any identity is accepted, and `RecordView::contradicts` is true for any
  latched unresolved record. This also closes the same hole on origin/goat2, where the latched screen
  mark let a code.run identity through to auto-allow.
- P1 nested conflicts: `nested_routing_conflict` (every surface.call/goat_call level: ToolName /
  tool_name must be GOAT's dispatcher, server must be goat) now runs before `is_code_run_tool_call`
  accepts a target, so `{path:surface.call, args:{path:code.run, server:foreign}}` is unresolved,
  never Code Mode.
- P2 execute gate: `is_structured_mcp_proxy` also needs `name: call_mcp_tool` or the title
  `MCP Tool <ToolName>`; the exit-code exemption by name never applies when a shell command field is
  present.
- P2 eagerMcpServers: ACP `_meta` is the protocol's extension point; agents that do not know a key
  are expected to ignore it. Not verified against every older agy build (NOT RUN: live older agy).
- Parsing: GOAT's MCP server receives an object and rejects unknown fields; if agy forwarded a string
  unchanged, the call fails at the server after an approval that named its decoded target. The strict
  rules only ever resolve a string the server would read the same way when decoded.

## C-Gate round 1 (FAIL) fixes

- P1 (also on origin/goat2): `ToolName: goat_call` with a foreign `tool_name` alias and
  `Arguments: {path: code.run}` counted as Code Mode and could be auto-allowed. `is_code_run_tool_call`
  now needs every identity alias to name the dispatcher, and `screen_class` returns Unresolved when
  GOAT's server is named but an alias names another tool (a foreign server keeps the Screen class).
- P2: the exit-code exemption by name needs an object rawInput without shell fields; a bare result
  update is judged as on origin/goat2.

## C-Gate round 2 (FAIL) fix

- P1 (also on origin/goat2): identity aliases naming different tools (`ToolName: goat_call` or
  `goat_run` beside `tool_name: goat_screen_run`) were read one alias at a time, so a screen mark could
  accompany a Code Mode identity and be auto-allowed. `mcp_tool::identity_aliases_conflict`
  (server/ServerName; ToolName/tool_name/tool-with-server must agree) makes `mcp_call` name no tool,
  and `Claim.alias_conflict` (latched in the record) refuses with ALIAS_CONFLICT_REASON before any
  identity is accepted. Contracts calls a dispatcher alias mix an unresolved goat_call.

## C-Gate rounds 3-4

- r3 FAIL (both on origin/goat2): Grok's use_tool rebuild erased an alias conflict before the check;
  `_meta.serverId`/`toolName` were never compared with rawInput. Fixed: `call_identity_conflict`
  (raw aliases, `_meta` vs `ServerName`/`ToolName`, and a marked wrapper's `server`/`tool`), judged
  before and after flavor normalization in `claim_of_payload` and `CallRecords::observe`.
- r4 PASS-WITH-FIXES: the remaining pre-existing gap (marked wrapper `tool` vs `_meta.toolName`) is
  fixed in the same helper. Open P2: the alias check reads top-level `ToolName`/`tool_name`/`ServerName`
  even for an ordinary tool whose own arguments use those names with different values; such a call
  is refused with an honest reason rather than identified.

## Final proof (HEAD of the PR branch)

- cargo fmt --all --check: 0. cargo clippy -p goat2-contracts -p goat2-engine-acp -p goat2-host-ports
  -p goat2-engine-claude --all-targets -D warnings: 0.
- cargo test -p goat2-contracts: 0. cargo test -p goat2-host-ports: 0.
- cargo test -p goat2-engine-acp -- --skip timeout_kills_grandchild_process_group: 0 (887 passed).
  The skipped `agents::grok_sign_in::tests::timeout_kills_grandchild_process_group` (fake child, 400 ms
  deadline, unbounded `rx.recv()`) is intermittent on this Mac: it passed alone on this HEAD and on
  e27d98f8899, a2ba749c465, c49aab5b4fc, fd4538df65f, 4ba8bc7569a, and hung on other runs of the same
  binaries. It does not touch any code this change edits.
- cargo test -p goat2-engine-claude --no-fail-fast: 251 passed, 2 failed
  (tests/skill_discovery.rs plugin discovery), which fail the same way on origin/goat2 on this Mac.
- pnpm check:ratchets: 0. node scripts/check-discipline.ts origin/goat2 HEAD: 0 findings.
- NOT RUN: live agy 1.5.27 session; full CI lane; older agy against eagerMcpServers.
