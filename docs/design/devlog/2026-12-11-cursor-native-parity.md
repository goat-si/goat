# Native Cursor parity with the engine-helper driver

Status: done on branch `goat/74115504` (base `origin/goat2` `c8f8ccf5d3f`, merged with `bd88d646c74` after EH-1
#5177). Class C3: engine crate changes plus two minimal generic hooks in `goat2-engine-acp`. Closes the
Cursor rows of the EH-1 checklist (`docs/design/devlog/2026-12-11-engine-helper-retirement.md`) that
`cursor-agent acp` can serve; the default switch (`host_selection`) is not flipped here (EH-2).

## Evidence source

The macmini has `cursor-agent` 2026.09.18 installed, but its login has expired: `cursor-agent -p` answers
"Authentication required" and ACP `authenticate {methodId: "cursor_login"}` never answers. No live turn
was possible. Wire shapes therefore come from the installed CLI's own ACP server (its webpack bundle,
modules `src/acp/*.ts`, read only), confirmed independently by a parallel audit lane:

- `initialize`: `protocolVersion: 1`, `agentCapabilities {loadSession: true, mcpCapabilities {http, sse},
  promptCapabilities {image: true}, sessionCapabilities {list: {}}}`, plus `subagents: {}` only when the
  client sent `clientCapabilities.subagents` or `clientCapabilities._meta.subagents` (`src/acp/types.ts`).
- MCP call (`src/acp/tool-call-presentation.ts`): `tool_call {kind: "other", title: "<server>: <tool>",
  rawInput: {providerIdentifier, toolName, args}}`. Permission (`src/acp/session-resources.ts`
  `formatOperation`): `toolCall {toolCallId, title: "<name>: <tool>", kind: "other", status, content: [JSON
  text]}`, no `rawInput`; options `allow-once`, `allow-always`, `reject-once`.
- Subagents: the task call `rawInput {_toolName: "task", prompt, description, subagentType}`; with the
  capability, `subagent_spawned {subagentSessionId, name, task, _meta.cursor.toolCallId}` and
  `subagent_state_update {state: completed|failed|cancelled|disconnected}` on the parent, child updates
  on `sessionId = subagentSessionId`.
- `cursor/update_todos`, `cursor/task`, `cursor/generate_image` go out through the ACP SDK's `extMethod`,
  which is `sendRequest`: JSON-RPC requests with an id and no `sessionId`.
- `src/acp/agent-session.ts` `handlePrompt` first calls `pendingPromptCancel`: a second `session/prompt`
  cancels the running one. `session/prompt` answers `{stopReason}` only.

## EH-1 checklist

| Item | Before | Now |
|---|---|---|
| Screen approval identity | off | **on**: `src/mcp_identity.rs` rewrites Cursor's MCP input into the driver's marked wrapper and reads the permission's argument text; `tests/screen_identity.rs`; host-core pins flipped |
| Sign-in sources | `cursor-agent login` state, `CURSOR_API_KEY` | plus GOAT's stored browser sign-in from the helper (`src/stored_sign_in.rs`, same file and v1 shape, same backend, unexpired) as `CURSOR_API_KEY` for every session and probe command; helper's backend scoping of the host key/token; sign-out removes the file. The Cursor app/CLI login keeps working because cursor-agent reads its own store |
| Runtime | needs `cursor-agent` | unchanged (setup `can_install: false`); onboarding stays with EH-2 |
| Usage limits | API key only | API key (instance or scoped host), `CURSOR_AUTH_TOKEN`, stored sign-in. Not the CLI login: see below |
| Active steering | none | **ceiling**: a second prompt cancels the first (`handlePrompt`); steering by interrupt and restart stays |
| Subagents | none | **on**: task call as subagent, child session bound from `subagent_spawned`, child updates kept under the subagent (`src/subagents.rs`, `tests/subagents.rs`); `canWaitForSubagents` stays false (no wait or close call) |
| Thread snapshot | static false | static true (`loadSession`, as Grok and fx) |
| Plan text streaming, plan delta ids | no | **ceiling**: `cursor/create_plan` carries the whole plan |
| Native turn ids | weak | **ceiling**: `session/prompt` returns only `stopReason` |
| Memory withdrawal | ACP default (restart) | unchanged, as Grok and fx |

Found on the way: the native driver answered `cursor/update_todos` requests with `{}` and dropped the
todo list (it only handled a notification the CLI never sends). Now `ExtRequest::RespondWithEvents`
(generic, `goat2-engine-acp`) applies them; a per-session list honours `merge: true` by id and drops
cancelled todos like the helper's projection.

## Decisions

- **No Keychain or `auth.json` read.** The helper reads Cursor's `cursor-access-token` Keychain item
  (and `auth.json` elsewhere) during probes. That is the OPEN P1 "Cursor provider probe reads Cursor's
  Keychain item" and breaks `docs/design/os-side-effects.md` OS-KEYCHAIN (no read of another app's
  item outside a person's action). The native driver uses only GOAT-held credentials for usage. A
  person signed in only through the Cursor CLI keeps working sessions but sees no usage limits until a
  person-initiated "use my Cursor login" action exists (backlog item's own fix).
- **No port of `@cursor/sdk` login.** New browser sign-ins go through `cursor-agent login`; existing GOAT
  sign-ins keep working through the stored file.
- **Two generic hooks, default off:** `AcpFlavor::reports_subagent_sessions` (read child-session events
  on ACP v1) and `ExtRequest::RespondWithEvents`. A test pins the default for every other flavor.
- **Per-session flavor:** `Cursor::with_target` returns a fresh flavor per session, so the todo list never
  crosses sessions; the data dir is shared with the factory.
- A stored sign-in is reported authenticated like an API key; a revoked key surfaces at the first turn
  (`is_prompt_auth_error`).

## Delegation

Two gpt-6.1-terra (high) implementation slices (auth/usage, subagents) were started in their own GOAT
worktrees; both stopped without code because `cargo` on PATH there was the kache shim that could not find
Cargo. The coordinator approved building with `PATH=$HOME/.cargo/bin:$PATH` and keeping terra for the
read-only final review.

## Verification

- `cargo fmt --check`: exit 0.
- `cargo clippy -p goat2-engine-cursor -p goat2-engine-acp -p goat2-host-engines --all-targets -- -D warnings`: no
  warnings.
- `cargo test -p goat2-engine-cursor -p goat2-engine-acp`: 0 failed (goat2-engine-acp lib 635, all integration
  suites; goat2-engine-cursor lib, `acp`, `screen_identity`, `stored_sign_in`, `subagents`).
- `cargo test -p goat2-host-core --lib screen_`: 23 passed (both screen pins include native Cursor).
- `cargo check -p goat2-host --all-targets`: exit 0.
- `pnpm check:ratchets`, `pnpm check:parity` (0 findings), `check-discipline.ts origin/goat2 HEAD` (0 findings).

RED first: each new behaviour test was run against the change disabled (normalization a no-op,
`update_todos` through the old path, `reports_subagent_sessions` off, subagent extraction off, stored key
not handed to children) and failed; with the change it passes.

Review: one independent gpt-6.1-terra (high) read-only round, 0 P0/P1. Its two P2s were fixed forward: `Scope`'s
Debug no longer prints the key or token, and a todo request (which names only its `updateTodos` tool call) updates
the list of the session that reported that call, so a subagent's todos stay on its session.

NOT RUN: a live authenticated `cursor-agent acp` turn (expired cursor-agent login on macmini).
NOT RUN: Windows and Linux builds (CI).
