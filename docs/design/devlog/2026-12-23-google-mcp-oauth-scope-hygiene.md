# Google Workspace connector data: long-term memory and host log hygiene

## Goal

- Content read through a Google Workspace connector (calendar events, mail, files) never reaches
  GOAT's long-term memory by itself. A person can still ask for it to be saved.
- Host logs never hold Google response bodies, call arguments or text derived from them.

Work class C4 (privacy, log hygiene). Scope ruling by the coordinator, 2026-12-23: the scope pin,
`access_type=offline` and the discovery fix belong to `feat/bot-home-connectors-ux`. This branch does
not touch `catalog.rs`, `oauth/flow.rs`, `oauth/discovery.rs`, `connectors/src/lib.rs`, `health.rs`,
`connectors_http.rs`, `unified_manager.rs` or any client. No AI provider or plan gate.

## Baseline & Audit Evidence

Baseline `e23388f9f1` (2026-12-23). Everything here is from reading that commit unless marked observed.

### Paths into long-term memory

| Path | Can it carry Google content? |
|---|---|
| `TurnDigest` built in `crates/goat2-host-core/src/core/actor/finish.rs:559` | Raw tool output: no, the struct has no field for it. **Restated output: yes.** `final_assistant_answer` is the whole last answer |
| `extract/shard.rs` (deterministic) and `extract/llm.rs` (model) | **Yes**, both read `final_assistant_answer` and write `episodic/<date>/<device>.md` |
| Dreaming (`memory/dream/`) | Only by way of episodic entries and memory files. It does not read threads |
| Proactive project memory (`goat2-host-bot/src/bot/proactive/memory_sync.rs`) | No. Only ids, fixed state words and dates, enforced by types |
| `memory.remember` tool | **Yes**, by the agent's choice. Its guide says "Save without being asked when a turn reveals a durable fact" and has no exception for connector content |
| Claude Code auto memory, Codex memories | Written by the engine, outside GOAT's memory. GOAT can only instruct |

### Log sites

| Site | Finding |
|---|---|
| `goat2-host-mcp/src/oauth/gateway_tiers.rs:228` | **Leak.** Logs the auto-review classifier's free-text `reason` at info. The classifier prompt contains the raw call arguments, so the reason can quote an event title or a mail subject |
| `goat2-host-mcp/src/oauth/{flow,records,gateway,inject}.rs` | Server names, fixed codes, HTTP status numbers and store error kinds only |
| `goat2-host-connectors` other sites | Tool name and class, manifest name, store errors |
| `goat2-host-mcp/src/mcp/stdio_pool/transport.rs` | Server name only. The frame is not logged |

## Decisions

1. **The unit is the thread.** Once Google content is in a thread's context, any later answer can
   repeat it, so a per-run flag is not enough.
2. **The mark is durable.** `<data dir>/connector-private-output-threads.log` holds one thread id per
   line, append only, mode 0600. It holds ids and no content. If the file cannot be read, every
   thread counts as marked. A mark that cannot be saved stays in memory and is written with the next.
3. **Two places set it.** The OAuth gateway marks as soon as a request that can return content arrives
   for a Google Workspace server (by address, catalog preset or connector id), before any draft lookup
   or approval. Only a short list of methods counts as free of content, so an unknown method marks. The
   thread actor marks when an engine starts or completes a tool item that names a Google Workspace
   server, which also covers connectors the engine holds itself. Engines see a connector as
   `<settings name>_goat`, so a renamed connector is matched under that name and its address decides.
4. **It follows relayed content.** When a run ends, the thread counts as private if any thread linked
   to it over any number of links (parent, launcher, fork source, side chat owner) is marked. It then
   marks itself and the threads its report goes to. A message or attachment sent from a marked thread
   marks the thread that gets it. A thread also becomes marked when a `thread.*` or `task.*` read returns
   a result that names a marked thread, when it reads a marked thread's replies resource, and when a
   background wait on one delivers its result, because all of these can hold its answers.
5. **Only the assistant answer and the touched file names are left out of the digest.** The person's
   own messages still feed memory, and `memory.remember` stays available for explicit requests.
6. **Agents are told the same rule** in the `memory.remember` description and guide and in the
   `memory.edit` guide. The session prompt has 7 bytes left in its budget, so the rule is not repeated
   there. `bot.notes_change` already saves only what a person's message asked for.
7. **Auto review logs a fixed code.** Reasons the host sets itself are logged as they are. Any text
   from the classifier is logged as `classifier_reason`.

**Trade-off, confirmed by the coordinator on 2026-12-23.** The host blocks the automatic path. An agent's
own `memory.remember` or `memory.edit` call is guided and not blocked, because the host cannot tell whether
the person asked for it. The plan auditor preferred a person's approval card for those calls in a marked
thread. That was declined: the mark is permanent, so a bot's one thread would ask for approval at every
save after a single calendar read. An agent that ignores the guide can still save such content.

The cost of 4 is recall: one Google call in a large tree of linked threads stops answers in the whole
tree from being extracted. Facts the person states are still extracted.

## Plan audit (independent, read only, 2026-12-23)

Verdict NEAR-PASS, no P0, four P1.

| Finding | Outcome |
|---|---|
| P1-1 links missed side chats, launched threads, merge-backs and more than one hop | Fixed: decision 4 |
| P1-2 `memory.edit` was missing from the write paths | Fixed as guidance: decision 6 |
| P1-3 `memory.remember` should need a person's approval card in a marked thread | Not built, see the trade-off above |
| P1-4 the instruction line breaks the prompt budget | Fixed: the rule lives in the tool guides |
| P2 mark before draft lookup, allowlist of methods, mark on item start, file names, unavailable service counts as private | Fixed |
| P2 engine-held connectors used by native subagents, deleted children, remote relays | Open gaps |

## Diff review (independent, read only, 2026-12-23)

Reviewed `2494bc2d9d`. Verdict NEAR-PASS, no P0, one P1. The reviewer did not count the missing approval card
as a blocker and confirmed that no file of the other lane is touched.

| Finding | Outcome |
|---|---|
| P1 `thread.status`, `thread.list` and `thread.send_attachments` moved content without the mark | Fixed: one check on every read tool's result, and the mark on send moved to the path both sends share |
| P2 `thread.send` marked any id it was given | Fixed: marked only after the target is found on this machine |
| P2 the rule was missing from the `memory.remember` description | Fixed |
| P2 no tests for the relays | Fixed: `content_moved_between_threads_moves_the_mark` runs them through the whole MCP router |

Second round, on the fix delta (`afaba78b8e`): NEAR-PASS, no P0, one P1.

| Finding | Outcome |
|---|---|
| P1 the `goat://threads/{id}/replies` resource is read outside the tool dispatcher | Fixed in `thread_replies_read`, with a test |
| P2 a wait promoted to the background delivers its result without the mark | Fixed, with a test |
| P2 reads that only name threads, such as `bot.list`, marked the caller | Fixed: only `thread.*` and `task.*` reads count, with a test |
| P2 `board.read` names members and not threads, so it never marked | Claim removed. Listed as a gap |
| P2 `thread.send` marks the target before the permission checks | Kept. A message held for a person's approval is delivered later, and the early mark covers it. Only a marked thread can do this, and the target loses only automatic extraction of its answers |

The repository allows two review rounds. The round two fixes, and the later fix for renamed connectors
(reported by another lane as the `_goat` suffix), are covered by tests and were not reviewed again.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/google-mcp-oauth-scope-pin-and-hygiene` | this entry | see the pull request |

## Verification Proofs

On `6d3736e0d0`, the last commit with code, on Linux x86_64 with `RUST_TEST_THREADS=4`:

| Command | Result |
|---|---|
| `cargo test` for `goat2-host-connectors`, `-mcp`, `-mcp-catalog`, `-mcp-dispatch`, `-core`, `-memory`, `-ports` | 2846 passed, 0 failed, 2 ignored (they need a herdr-core binary and GitHub sign-in) |
| `cargo test -p goat2-host --test core_behaviour --test memory_injection --test memory_tools --test end_to_end` | 373 passed, 0 failed, 2 ignored (they need a signed-in Codex) |
| `cargo clippy --all-targets -- -D warnings` for the same crates without `-memory`, plus `goat2-host` | clean |

Failing first:

- With the old gateway and log code put back, the three `oauth::tests::private_content` tests failed. The log
  capture showed `reason=REASON_CANARY invites Dana to the offsite` on an INFO line.
- With the mark ignored in the digest, the three memory tests in `core_behaviour/private_output.rs` failed
  because the event text was in the episodic file.
- `a_connector_is_known_by_the_name_engines_see` failed before the `_goat` name fix.
- The relay test `content_moved_between_threads_moves_the_mark` was written with its fix and was not run without it.

Build machine: `scripts/disk-preflight.sh` found enough disk but refused the machine, because kache and the
OpenSSL headers are not installed. The builds ran without kache, with unpacked OpenSSL headers and a
`libstdc++` link in the lane's scratch folder. No global config was changed.

- NOT RUN: `cargo test --workspace`, macOS and Windows builds, the other `goat2-host` integration tests.
- NOT RUN: a live Google account. The Google server is a local fake with the Google preset.
- NOT RUN: tests on the merge with a newer `goat2`. `git merge-tree` with `bd137fffd7` had no conflicts.

## Open Gaps

- An agent's own memory writes are guided, not blocked (see the trade-off).
- Posts on a thread board carry no mark. Members are usually linked as parent and child, which covers
  them. A thread moved under an owner in the sidebar is not.
- Content relayed from a thread on another machine does not carry the mark. Neither does a
  child deleted before its parent's run ended.
- A native subagent that uses a connector held by the engine itself may report no tool item, so
  nothing marks the thread.
- Threads that read Google content before this change are marked at their next Google call. Memory
  entries written before it are not changed.
- Claude Code and Codex keep their own memory files outside GOAT's memory. This change does not reach
  them.
