# MCP server requests, large tool lists and the sign-in card

## Goal

- An external MCP server that GOAT reaches through its gateway can ask the person a form question
  (`elicitation/create`) or ask for one model answer (`sampling/createMessage`). A person decides each time.
- A server with more than 12 tools no longer puts every full schema into the prompt.
- When a server needs a new sign-in, the thread shows a card that starts it.
- The `stdio_pool` tests pass on macOS, and `thread.launch` has room again under its describe limit.

Class C4 (authorization, credentials, an outside party reaching the person and the model). Lane W3-L2 (P1-14).

## Baseline & Audit Evidence

Base: goat2 `e6651fe359702ca4a89b905ade3747a8aeb916f4` (contains #7333). Read from code at that commit.

| # | Finding | Where |
|---|---|---|
| 1 | Engines are the MCP clients. The host sees external traffic only at `/mcp/gateway/<server>`: servers with a sign-in record, managed connectors and Google. Other servers are mounted directly | goat2-host-mcp/src/oauth/inject.rs gateway_servers |
| 2 | Codex, Claude and the ACP engines already turn an elicitation into a card when they declare the capability | engine-codex approvals/elicitation.rs, engine-claude engine/inner_control.rs, engine-acp elicitation.rs |
| 3 | On a registered connector the answer to such an elicitation is refused: a JSON-RPC item without `method` is `invalid_jsonrpc_method` | goat2-host-connectors/src/scope.rs evaluate_single_item |
| 4 | The gateway streams `sampling/createMessage` to the engine without a check. An engine without elicitation support never gets a form | oauth/gateway.rs stream_back |
| 5 | A sign-in failure answers `-32001` with a typed `mcp_oauth_reauth` action. Nothing opens a card in the thread | oauth/gateway.rs gateway_auth_error_response |
| 6 | `tools/list` passes through whole. Only tools set to Blocked are removed | oauth/gateway.rs, scope.rs SseToolListFilter |
| 7 | `lazy-stdio` answers `tools/list` from its cache, also whole | goat2-acp-mcp-bridge/src/lazy_stdio.rs |
| 8 | `stdio_pool` has no caller outside its tests. Its fake servers use `\\|` in `sed`, a GNU extension | goat2-host-mcp/src/mcp/stdio_pool_tests.rs |
| 9 | `McpDispatch::tools` already installs a host-backed port from the dispatch crate, so new host effects need no line in goat2-host-core | goat2-host-mcp-dispatch/src/surface.rs, chrome_authorizer.rs |
| 10 | Hand-off targets are an open enum. Older clients show an unknown kind as a plain hand-off | goat2-contracts/src/handoff_request.rs |

## Wiring

| Capability | Contract | Pure logic | Host effect | Surface |
|---|---|---|---|---|
| Server requests | `McpThreadPrompts` port (goat2-host-mcp) | `oauth/server_requests.rs`: SSE event split, checks, limits, answers | `mcp_thread_prompts.rs` (dispatch crate): cards, waiting, model call | existing question and approval docks |
| Large lists | none | `tool_catalog.rs` (bridge crate, layer 0) | gateway and `lazy-stdio` | engine tool list |
| Sign-in card | `HandoffTargetKnown::McpSignIn` | need marker on the gateway answer | same dispatch file | new dock card, plain hand-off on older clients |
| Hygiene | none | tests, guide text | none | none |

## Plan audit

Independent reviewer (Opus 5.6, high), one round: GO-WITH-FIXES, no P0, four P1. All four were checked in the code and taken in.

| Finding | Change |
|---|---|
| The background text call is not proven free of tools, so a server could read files through it | Sampling runs only through `generate_text_isolated` on a driver that proves it is tool-free (decision 6) |
| Codex accepts an empty form by itself in full access, and a bot's engine could answer too | The host handles every form of a gateway server. The engine never sees one (decisions 1 to 4) |
| The sign-in answer drops the named account, and a missing scope looks signed in | Account and reason travel with the card (decision 9) |
| Host-opened cards had no defined end | `grant_mcp_` ids with a run, and a reconciled sign-in card (decisions 7 and 9) |

## Decisions

1. **Who handles a server request.** The host, always. `initialize` passes through the gateway, which sets `elicitation` and
   `sampling` to what the host offers for this thread and removes what the engine declared. An empty form would otherwise be
   accepted by Codex without a person in full access.
2. **Eligibility** is the rule `ui_request` uses: an owner's own user thread with full personal capabilities. The capability is
   offered to such a thread also while no client is connected. The card needs a live client. Every other thread (bots,
   workers, outside lineage) is offered nothing. What arrives anyway is answered without a card: `cancel` for a form,
   a JSON-RPC error for sampling.
3. **Never on to the engine.** Form and sampling requests are taken out of every answer, as event stream and as JSON. The
   engine still gets `ping`, and `roots/list` from a server that is not a registered connector. Any other request is answered
   `-32601`. The event id of a removed event is kept, so a resumed stream continues at the right place. The event reader takes all three
   line endings of the format. It replaces `SseToolListFilter`, which missed bare `\r`.
4. **Answers from the engine** pass only when their id belongs to a request the gateway handed on in this session, once, and they
   hold `jsonrpc`, `id` and exactly one of `result` and `error`. This also fixes finding 3 for `ping`.
5. **Forms.** Read by the existing ACP form parser. At most 12 fields and 64 KiB of schema. A form that asks for a secret is
   declined, because answers are written to the thread log. A form without fields becomes an approval. URL mode is not offered and gets `-32602`.
6. **Sampling.** Text only, no `tools`, at most 3,600 characters of input, so the card shows all of it on every client. The
   answer has the same limit. Offered only while the background model's driver proves a tool-free call (today Claude). The model gets
   the server's messages and nothing from the thread, whatever `includeContext` says. The proof does not cover the person's own global
   instructions, so a second card shows the answer before it is sent. Only `accept` counts. Both cards ask in every runtime mode, and a typed "yes"
   does not answer them.
7. **Limits and end.** Two requests at a time per session, one deadline of 270 seconds for all steps (the ACP bridge ends a call
   after 330). A Decline holds for that server until the run ends. The cards have a `grant_mcp_` id and the run's id, so the existing end of a run
   closes them. They close too when the engine drops the call, the server cancels, or the time passes. Before anything is
   sent, the gateway token, scope, server address, connector state and credential are checked again.
8. **Large lists.** More than 12 tools, or a paged list: every tool keeps its name and all fields except these: the description
   is cut to 160 characters, the input schema to property names, simple types, short enums and `required`, and the output schema and
   icons go. One added read-only tool on the first page, `goat_describe_tools`, returns full entries by name or search. Names
   do not change, because bot allowlists, approval tiers and external-send rules match exact names, and engines already
   prefix the server name. A call goes upstream unchanged. The short form is used only when it is smaller, not for engines that
   defer MCP tools themselves (Claude, Grok, mhc), and not for a server that already has a tool of that name. In the gateway a call of
   `goat_describe_tools` becomes a new `tools/list` request before any check runs. Later pages repeat all checks, at most 10 pages.
9. **Sign-in card.** Opened from a marker on the gateway's own sign-in answer, with the account that was used, or when a server's
   body holds `-32001` together with a text that says the sign-in failed. The code alone is not enough, since servers use it for timeouts
   and lost sessions too. One open card per thread, server and account. Dismissing it holds until the run ends. It is a
   thread-level hand-off: a sign-in for that account closes it, and so does removing the server or giving it its own header. A card for missing scopes ends
   with its challenge after 15 minutes. Cards of an earlier host process are withdrawn at start, and the next call opens a new one. No card for a server
   with its own header, for a renewal that failed for now, or after a renewal that worked. No card either in a
   thread that people outside GOAT read. The agent is still told where to sign in.
10. **No card for directly mounted servers.** GOAT does not see their traffic. Routing them through the gateway would refuse
    private network addresses that work today.

goat2-host-core gets no added lines in total.

## Tests that must fail first

- An engine's answer to a forwarded `ping` reaches a registered connector, once. An unknown id, a form answer and a mixed-case `Method` are refused.
- `sampling/createMessage` never reaches the engine: approved, declined, no client, bot thread, port missing.
- A form opens a card whatever the engine declares, and its typed answer reaches the server with the session id.
- A secret field, an oversized form and URL mode are answered without a card.
- `initialize` offers form and sampling only for an eligible thread, and never what the engine declared.
- Events split over chunks, all line endings, several data lines, a batch in one event, a plain JSON body, an event id on a removed event.
- Scope withdrawn while a card is open: nothing is sent.
- 12 tools pass byte for byte. 13 are shortened, as JSON and as an event stream. `goat_describe_tools` by name, by search, over pages, with a Blocked tool.
- A sign-in failure opens one card for two calls. A `-32001` timeout opens none. A completed sign-in closes it.
- `thread.launch` stays at 7,350 bytes or less.

## Verification Proofs

Open.

NOT RUN: the `cxc` state commands (the CLI is not installed on this machine). The phases are recorded here.

## Open Gaps

Open.
