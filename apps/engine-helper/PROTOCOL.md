# engine-helper stdio protocol (v1)

`apps/engine-helper` runs GOAT v1 engines that only exist as Node SDKs (Cursor @cursor/sdk,
OpenCode @opencode-ai/sdk/v2, Muse @muse-code/sdk) behind one stdio shape. The Rust side is
crates/goat2-engine-sdk (HelperFactory), which implements goat2-engine-api over it.

## Processes

- **One helper process per GOAT thread**, started by the host like a Codex app-server: own process
  group, nice +10, killed with its group. A crash (SDK bug, OOM, process.exit in a library) ends
  only that thread's run; other threads and engines keep running.
- Entry: node apps/engine-helper/src/main.ts (Node >= 22.18 strips types; GOAT 2 pins 26.12.1).
  SDK packages stay in node_modules beside the entry (the Cursor SDK loads Webpack chunks and
  native modules from disk, v1 provider-cursor/src/server/sdk.ts:1-6).
- Shipping: stage with `scripts/stage-engine-helper.sh <out>` (not a bare `pnpm deploy`): one `effect`
  (this package depends on the catalog `effect` so `@opencode/client`'s exact optional peer
  `effect@4.0.1` does not install a second copy), pnpm's `.pnpm/@*` hash dirs dropped, `*.map`, `*.d.ts`,
  effect `src/` and docs removed; 337 MB -> ~57 MB (2026-11-30), budget 100 MB.
- stdout carries protocol lines only. The helper re-routes console.* and stray
  process.stdout.write to stderr before any SDK loads. stderr is diagnostics; the host keeps a
  tail and never logs credentials from it.
- stdin closing means the host is gone: the helper shuts the engine down and exits.

## Framing

UTF-8 JSON, one object per line, LF-terminated (a trailing CR is stripped). Lines that are not JSON
objects are ignored and logged by length only (v1 provider-pi/src/server/rpc.ts framer rule).

## Host -> helper: requests

Every request has a numeric id and gets exactly one response {id, result} or
{id, error: {code, message}}. code is one of bad_request | unavailable | start_failed | unsupported | transport | refused,
mapped to EngineError on the Rust side.

| method | params | result |
|---|---|---|
| initialize | {protocol: 1, engine: cursor/opencode/muse/fake, threadId, cwd, resume: string or null, modelSelection, runtimeMode, mcp: {url, bearerToken}, instructions: {appendSystemPrompt?, firstMessagePreamble?} or null, launch: {binary?, args?, env?} or null, externalMcpServers?, nativeSubagentLimit?, interactionMode?, skills?: {skillDirs?, builtInSkills?, screenCodeSkillPath?, browserSkillPath?, computerUseSkillPath?} or null} | {engineRef, unreadSteersCancelledOnExit?: true} (engineRef: the engine's own session id, written to the card; unreadSteersCancelledOnExit: when the helper dies, the driver reports every accepted steer that has no steer_updated as cancelled before exited, and the host requeues it; the engine takes back, on its next start, only the steers still waiting in its inbox. A steer the engine delivered just before the helper died, before its steer_updated was written, is in the session history yet reported cancelled, so a requeue can repeat it; the helper writes steer_updated as soon as the stream shows a delivery to keep that window small. Without the flag an accepted steer with no steer_updated counts as read) |
| turn.start | {inputs: [{inputId, text, attachments}], settings: {modelSelection, runtimeMode, interactionMode?}} | TurnStartResult |

Each attachment is a goat2-contracts ChatAttachment plus path: the absolute path of its saved file
(resolved by the host's AttachmentResolver), or null when the host could not find it.
| turn.steer | {turnId, inputs} | SteerResult |
| turn.continue | {key, inputs, settings} | TurnStartResult: run the continuation offered under key; declined when the engine has no continuations or no longer holds the key (the host then drops the input) |
| turn.interrupt | {turnId} | {} |
| request.answer | {key, answer: {outcome, text?, answers?}} | {} |
| session.set_config | {settings: {modelSelection, runtimeMode}} | {}; error code unsupported when the engine has no in-session switch (EngineError::Unsupported) |
| session.withdraw_memory | {instructions: {appendSystemPrompt?, firstMessagePreamble?} or null} | {}: memory went off (or the thread's memory ceiling changed) after the session started with GOAT memory in its instructions; the engine replaces every copy of its instructions it keeps for later provider calls with these (built without memory; null: none). OpenCode 2 rewrites the server session's `goat` instructions entry (bounded, 10 s; "" when there are none); OpenCode 1.x, Cursor and Muse replace the instructions they hold for their next prompt. A plain request (never gated). An error (transport) means the copy may still hold memory: the host stops the session |
| generate_text | {protocol: 1, engine: cursor/opencode/muse/fake, model, reasoningEffort: string or null, prompt, outputSchema, cwd, timeoutMs, launch: {binary?, args?, env?} or null, instanceId?, credentialPath?} | {value}: one-shot structured JSON output outside any thread, without tools or workspace mutation; `shutdown` or closing stdin aborts an in-flight call |
| shutdown | {} | {}, then the helper exits 0 |

probe answers a goat2-contracts ProviderProbeResult. It may add capabilities: a ProviderCapabilities
the engine selected for what is installed (OpenCode reports its generation's flags). HelperFactory
then returns them from capabilities() until the next successful probe (status ready or warning);
a successful probe without the field goes back to the static set in
crates/goat2-engine-sdk/src/capabilities/. A probe answering status error or disabled leaves the
last successful capabilities in place.

A probe result may also carry the engine's skills and slash commands, shaped as GOAT 1's provider
status carried them (v1 packages/contracts/src/server.ts:131-156 @916b5ccc1b2): `skills`:
[{name, path, enabled, description?, scope?, displayName?, shortDescription?, userInvocationOnly?,
userInvocable?}] and `slashCommands`: [{name, description?, input?: {hint}}]. With `cwd` null they are the
machine lists (v1 machine snapshot); with a `cwd` they are that folder's lists (v1 `snapshotForCwd`).
When a folder read fails the result has `catalogError` (a message without secrets) instead of both
lists, and the caller keeps the folder's previous lists (v1 failed that workspace snapshot). Both
absent means the engine reported none. The Rust side decodes them into goat2_engine_sdk::catalog
until goat2-contracts carries probe fields for them. Per engine: Cursor scans SKILL.md roots
(engines/cursor/skills.ts); OpenCode 1 reads app.skills and command.list, OpenCode 2 skill.list and
command.list (engines/opencode/catalog.ts, engines/opencode2/probe.ts). Pi and OmO run in Rust
(crates/goat2-engine-sdk/src/pi/probe.rs, RPC get_commands).

TurnStartResult: {status: "accepted", turnId} or {status: "declined" / "refused_unowned" / "unknown",
reason}. SteerResult: {status: "accepted"} or {status: "declined" / "refused_unowned" / "unknown",
reason}. Same meaning as goat2-engine-api (docs/structure/30_wire.md).

## Helper -> host: events

{event: EngineEvent} lines, in order. EngineEvent mirrors goat2_engine_api::EngineEvent:

| type | fields |
|---|---|
| text_delta | turnId, itemId, text (never stored) |
| session_request_opened | key, itemId or null, kind, summary, item or null: a request outside any GOAT turn (EngineEvent::SessionRequestOpened); answered with request.answer, closed with request_closed |
| continuation_requested | key, text: the engine holds a turn it wants to run when the thread is free (EngineEvent::ContinuationRequested); a later one replaces a pending one |
| continuation_withdrawn | key: the engine no longer holds that continuation (EngineEvent::ContinuationWithdrawn) |
| content_delta | turnId, itemId, streamKind (goat2-contracts ContentStreamKind: assistant_text, reasoning_text, reasoning_summary_text, plan_text, command_output, file_change_output, unknown), text (never stored). Stream on the item's own id, then item_completed with the same id; an item's first delta fixes its kind. text_delta is the assistant_text shorthand. |
| item_completed | turnId, item, locator: {turnId, itemId} or null |
| request_opened | turnId, key, itemId or null, kind: approval/question/signin, summary, item or null |
| request_closed | key |
| auth_required | turnId or null, url or null, message, key (optional, string or null: answered later with request.answer accepted/declined, each key at most once) (sign-in needed; host opens a signin request) |
| token_usage | turnId or null, usage: goat2-contracts ThreadTokenUsageSnapshot (camelCase; usedTokens required) (the run's latest snapshot; not stored as an item) |
| subagent_update | turnId or null, subagentId, status (TurnItemStatus), title or null, progress or null (not stored) |
| turn_finished | turnId, outcome: {type: "done"} / {type: "failed", reason} / {type: "interrupted"} |
| steer_updated | turnId, inputIds (the steer's inputIds), status: {type: "completed"} (the engine read it into the turn) / {type: "cancelled", reason} (accepted but never ran) (not stored) |
| exited | reason (the engine is gone; the helper exits right after) |

item is a goat2-contracts TurnItem without threadId, runId, ordinal and providerThreadId; the Rust
driver fills those (thread id from the session, ordinal counted per session, provider thread id =
engineRef) and validates the result against TurnItem. An item that does not validate is dropped with
a log line, never forwarded half-formed.

{log: {level: debug/info/warn/error, message}} lines are diagnostics for the host log.

## Fakes

engine "fake" is a scripted engine for driver tests: plain text echoes with deltas, "ask" opens a
question, "approve" opens an approval, "crash" exits mid-turn, "hang" never finishes until
interrupted. Per-engine fake SDKs replace the real package: GOAT2_ENGINE_HELPER_SDK_<ENGINE>=<module
path> (for example GOAT2_ENGINE_HELPER_SDK_CURSOR) makes the engine import that module instead of
the npm package. Tests never need a login or a network.
