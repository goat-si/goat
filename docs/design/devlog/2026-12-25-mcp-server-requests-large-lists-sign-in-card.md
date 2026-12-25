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

## Code review

Independent reviewer (Opus 5.6, high), three passes. The last one ended with GO and no open P0 or P1.

| Pass | Finding | Change |
|---|---|---|
| 1, P1 | An answer with another content type, or JSON that only lenient clients read, went past the filter. A ping could open an id that a form's answer then used | Everything but an event stream is read as JSON, and the gateway names the type itself. Unreadable JSON never goes on. Only an exact ping or roots/list request opens an id, and it takes its own kind of answer |
| 1, P2 | No limit on the host's own answers, no time limit on sending one, and a broken connection closed the person's card | 16 open answers per session, 30 seconds to send, and the card closes only when the engine leaves |
| 2, P1 | A tool result with half an emoji was dropped | Half surrogate pairs are replaced before anything reads the text. When a message still cannot be read, the engine gets an error at the end of the stream |
| 2, P1 | A 202 with a word in its body became a 502 | 202 and 204 go back without a body, and so does a text answer when no request waits |

The merge of goat2 35f7f0c3a7 brought declarative connectors into the gateway. GOAT answers for those itself, so it never sends one of its own answers to their address.

The merge of goat2 b4432d48e7 brought the Google Workspace AI-transfer policy (#7355) into the gateway. The two work together like this:

- An answer that can hold Workspace data is checked before each event, or before the whole body, and only then read by the
  message filter. Without consent no card opens, no request of the server is answered and the engine gets nothing of it.
- Sampling sends a server's words to the background model. It is offered and run only when that model may get the data of the
  server and the thread, by the same check as the auto review of connector calls (`may_review_call`).
- An answer of the engine that no open request waits for is refused with 400 before the policy is asked. #7355 answered 403.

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

All cargo commands ran with one job under the machine's shared lock.

| Check | Commit | Result |
|---|---|---|
| goat2-host-mcp library tests | 98eb57336348 | 480 passed, 1 ignored |
| goat2-host-mcp-dispatch tests | 98eb57336348 | 797 passed, 1 ignored |
| Clippy with warnings as errors, ten touched crates, all targets | 98eb57336348 | clean |
| Tests of the bridge, client-core library and generated contracts, after the merge | 98eb57336348 | passed |
| Tests of the bridge, contracts, client-core, connectors, gateway, catalog and ports crates | cafa24b7d3b6 | passed, except two client-core tests about delete_finished_threads that goat2 itself failed at this base. #7337 fixes them, and it is merged here |
| Web type check, unit tests, entry bundle, translations | 98eb57336348 | type check clean, 12,168 tests passed, translations and entry bundle passed (live-voice-session 20,918 of 21,000 bytes). 17 tests in four untouched files failed in the full run. Run alone, 6 fail, and the same 6 fail with the web files of goat2 35f7f0c3a7 on this machine (Node 22 has no Blob.stream in jsdom). The type check needs a heap of about 6.7 GB with and without this change, more than the 6 GB the script allows, so it ran with 9.5 GB |
| Ratchets, parity, layers, discipline | 98eb57336348 | passed. Three waits in tests carry their reason for the discipline check |
| Browser test of the card, Light and Dark | 98eb57336348 | 4 passed |

NOT RUN:

- The stdio pool tests on macOS. On Linux they pass with GNU sed in its POSIX mode, which refuses the old patterns.
- A real external server with a real engine. The gateway tests use a scripted server, person and model.
- The goat2-host integration tests, the full workspace tests and CI.
- The card on iOS and Android. They show it as a plain hand-off, and no file of those apps changed.
- The cxc state commands (the CLI is not installed on this machine). The phases are recorded here.

## Open Gaps

None of these blocks. All were found in review or while building.

- A describe call answers 502 when the tool list holds half an emoji. The short list itself works.
- When a server keeps the stream open after an unreadable answer, the engine waits until its own timeout.
- An unreadable message on a stream that is resumed later can bring the error before the real answer.
- An answer with id "5" to request 5 does not count as answered for that error.
- A new sign-in failure after a dismissed sign-in card withdraws an open request for more access and shows nothing instead.
- A dismissal made while no run is active can hold in a later idle time. Turning a server off and on does not clear a dismissal.
- "Take over" on a phone ends the thread's running screen cell, as for every hand-off, although this card needs no screen.
- A server that sends a web page as a successful answer to a request now gets a clear refusal. Before, its text went to the engine, which could not read it.
