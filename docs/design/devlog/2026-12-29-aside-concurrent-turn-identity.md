# Aside concurrent turns: which turn is calling

## Goal

Any number of Aside turns run at once, and each MCP call acts as the thread that made it. A call that does not say which
turn it belongs to stays an outside client's. The tool list Aside keeps does not change when a turn starts or ends.

## Baseline & Audit Evidence

Baseline `52ab93e2ca` (2026-12-29), `goat2` merged at `2123945b07`. Aside CLI 2.26.1213.1715, Aside daemon 2.0.2653.51.
`path:line` below is for the merged branch.

How the requests were observed: Aside's own `McpManager`, `McpClient` and HTTP transport code was taken out of the daemon and
run against a recording server, with helper functions around it replaced by stand-ins. This is not a live Aside turn. The
runtime was Node 26, so default headers such as `user-agent` may differ in the daemon.

### What Aside sends

1. `tools/call` has `{"name", "arguments"}` and nothing else. There is no `_meta`. The headers are the configured ones, the
   protocol version and the runtime's defaults. The tool wrapper gets no conversation or tool call id to pass on.
2. Two conversations that made the same call sent the same headers, the same JSON-RPC id and the same body.
3. Aside echoes an `Mcp-Session-Id` when the server issues one. Each open conversation has its own MCP client, but nothing in
   the id names the GOAT thread, and Aside may replace the client between two turns.
4. MCP servers are settings of the account. `sessions.create` takes no MCP servers, headers or environment per session.

### Why tools disappeared

1. Aside reads `tools/list` with a separate short-lived client: when a server is saved or turned on, on "refresh tools" and in
   one migration. A conversation never reads it. It uses the list saved for the account.
2. `list_tools` showed `goat_screen_run` and `goat_run` only for a thread's grant, so a refresh without a running turn saved a
   list without both. The changed list also makes Aside rebuild the tools of its open conversations and forget the loaded ones.

### What the old code got wrong

Whole host and real HTTP, on the baseline, before any production change:

| Test | Result on the old code |
|---|---|
| `a_silent_turn_never_gets_the_grant_of_the_turn_with_output` | FAILED: the other thread got the report |
| `an_aside_conversation_outside_goat_never_gets_the_grant_of_a_running_turn` | FAILED: the running thread got the report |
| `the_tool_list_does_not_depend_on_a_running_turn` (now `asides_tool_list_does_not_depend_on_a_running_turn`) | FAILED: 2 tools without a turn, 4 with one |

`aside-acp` locks one session at a time (`crates/goat2-aside-acp/src/state.rs:102`, `session-<acp_session_id>.lock`). Turns of
one account do run together, so the reason `working_turn()` gave for its guess was false.

## Decisions

Design by this lane, approved with conditions by the parity reviewer on 2026-12-29.

### A. An id for each turn, sent back as a tool argument

1. The host makes a random id (`goat-turn-` and 32 hex digits, `crates/goat2-engine-api/src/goat_turn.rs`) before the message goes
   out and keeps it in a lease with the run (`crates/goat2-host-core/src/core/actor/begin_run.rs:380`). Only for an Aside account that
   shares its thread, never for a confined thread. A call that arrives before the turn is accepted waits at the start gate.
2. The id goes to `aside-acp` in `_meta` of `session/prompt`. `aside-acp` puts it in a line under the message, on both
   transports, for the first message, for steers and for a steer that runs again. An Aside on another machine gets no id: the GOAT
   there does not know it.
3. The tools listed to Aside have an **optional** top-level text argument `goatTurn`. `call_as`
   (`crates/goat2-host-mcp/src/mcp/aside_turn.rs:49`) takes it out before arguments are checked, keyed, logged or shown on an
   approval card. Calls inside a code cell keep the grant of the cell.
4. `working_turn()`, `has_output`, `note_output` and the upgrade in the HTTP auth step are deleted.

| `goatTurn` | What happens |
|---|---|
| Left out | Outside client. While a turn runs that the client could act as, the answer of a write has a note about `goatTurn`. It names no thread and no number |
| Names a running turn, and the client may act as it | The turn's thread |
| Names a running turn, but the token is weaker, the request came through a proxy or the setting is off | Outside client, as before. The answer of a write has a note that says so |
| Empty, malformed, unknown, of an ended turn, from before a restart, or inside `args` | Runs nothing, `goat_turn_invalid`. The answer names no id |

The third row is this lane's choice, as the conditions did not cover it. Refusing it would block every GOAT tool for a person
whose Aside signs in with a weaker token, because GOAT cannot know that token when it sends the message.

### The id never comes back

`aside-acp` removes ids from everything it writes (`crates/goat2-aside-acp/src/turn_id.rs`): tool inputs and outputs, answer and
thinking text, approval requests, errors and its saved summaries. It holds back text that may be the start of an id, also over
several chunks. A start shorter than `goat-` is written at once, because text often ends in "g" and must not miss a letter while
Aside pauses. If an id follows, only those letters of it were shown.

### B. A tool list that depends on the client only

1. `aside_tools` (`crates/goat2-host-mcp-dispatch/src/core/mcp_ops/aside_bridge.rs:41`) decides by the client token, the account
   setting and the host's switches. `goat_run` is left out when Code Mode is off, `goat_screen_run` when no screen surface is on.
2. Aside names itself `aside-browser` in `initialize`. GOAT answers with an `Mcp-Session-Id` that starts with `goat-aside-`. The host
   keeps nothing about it, so it works after a restart. Only `tools/list` reads it. Other clients keep the list they have.

### Security

- The id only selects a turn. The request still needs a loopback `Host`, no proxy header and a client token with full access and
  all 18 standard scopes. The setting, its approval card and the exclusion of confined threads are as they were.
- Every later use of a grant still checks the turn, the token and the setting (`aside_turn_refusal`).
- Another program with a full-access token no longer becomes the thread while one turn runs. The hint in the settings of the
  web, iOS and Android apps said that it could, and now says that each turn has its own ID.

### Alternatives not taken

| Alternative | Why not |
|---|---|
| Compare a call with the tool calls Aside streams | Two equal calls cannot be told apart, and an outside conversation can make the same one |
| `Mcp-Session-Id` alone | Separates conversations, but does not name the thread |
| `Mcp-Session-Id` linked by a secret in a first tool answer | Needs a refused first call for each connection. The CLI transport is not shown to stream tool answers |
| A server, address or token for each turn | Aside has these per account only. It would rewrite the person's settings and disturb open conversations |
| Header or `_meta` from Aside | Needs a change in Aside. It would be the better way if Aside adds one |

## Release notes

- **Refresh the `goat2` tools once in Aside's MCP settings after the update.** Until then Aside uses its saved list, which has no
  `goatTurn`, and Aside threads run as outside clients. The same is needed after thread sharing is turned on for the first time.
- **Aside Remote Control without a chosen host may pick another online machine.** The GOAT on that machine does not know the turn id
  and refuses each call that has it. No call goes to a wrong thread, but GOAT tools do not work in that turn. Choosing this machine as the
  host avoids it. A follow-up will send `goatTurn` only when the selected host is confirmed to be this machine.

## Antigravity and Aside

Both columns were read from code and tests. Neither was run against the real agents for this table. The count of
sessions in the row on native subagents is from the transcripts Antigravity saved on that Mac, read on 2026-12-29.

| Capability | Antigravity | Aside | Gap |
|---|---|---|---|
| Dispatch | The thread's own token in an MCP server of the session, `goat2-engine-acp/src/mcp.rs:288`. `a_codex_parent_starts_an_antigravity_child_with_a_live_transcript` | Client token and `goatTurn`, `goat2-host-mcp/src/mcp/aside_turn.rs:49`. `concurrent::eight_turns_of_three_accounts` | Aside limit: no MCP server per session. The model has to copy the id |
| Children | At most 32 running for each parent, `goat2-host-core/src/core/mod.rs:133` | The same limit. `a_call_that_names_its_turn_is_the_thread_until_the_turn_ends` | None |
| Native subagent GOAT calls | Nothing to hand on: the token is in the session's MCP server (`goat2-engine-acp/src/mcp.rs:288`) and in the agent's environment (`goat2-engine-acp/src/engine/factory_start.rs:486`), so a call over either counts as the thread's, whoever makes it. `acp_tool_fallback_hint_and_env_follow_active_mcp_session` covers the environment for ACP agents. No test has a native subagent make the call. Observed on one Mac: 0 of 119 recorded subagents used a GOAT tool, and 297 of 620 other sessions did | The message tells the agent to pass `goatTurn` on with the task, `goat2-aside-acp/src/turn_id.rs:28`. Without it the subagent's call is an outside client's. `aside_is_told_to_send_the_id_and_to_hand_it_to_subagents`, `a_task_for_a_subagent_comes_back_without_the_id` | Aside limit: a subagent is a conversation of its own and does not get the id by itself. The model has to hand it on. For both agents, a live subagent call is not shown |
| Report and wake | `goat2-host-mcp-dispatch/src/core/mcp_ops/schedules.rs:9`, the same code for every engine. `local_thread_launch_creates_starts_and_wakes_launcher` | `an_aside_worker_reports_its_own_result`, `turns::a_finished_child_wakes_its_aside_parent` | None |
| Steer | A prompt into the running turn from version 1.5.0, `goat2-engine-acp/src/agents/antigravity_flavor.rs:431` | `goat2-engine-acp/src/agents/aside.rs:103`. `a_remote_steer_goes_into_the_open_socket_and_the_turn_goes_on_under_it`, `a_steer_reaches_the_attached_cli_which_prints_its_answer` | Aside limit: `aside session steer` refuses other machines over the CLI |
| Stop | `goat2-engine-acp/src/engine/session_engine.rs:361`. `wedged_antigravity_prompt_stops_fast_and_respawned_session_succeeds` | The same call, then `goat2-aside-acp/src/remote.rs:597` or `src/cli.rs:197`. `a_cancel_answers_the_turn_and_a_steer_on_its_way` | None |
| Resume | `goat2-engine-acp/src/agents/antigravity_flavor.rs:367`. `idle_recycle_resume_loads_goat_tools_before_the_first_prompt` | `goat2-engine-acp/src/agents/aside.rs:98`. `a_resumed_session_keeps_its_folders_and_aside_gets_the_new_ones` | Aside limit: a changed model or option starts a new CLI session with a summary |
| Fork | Its own fork, also at a message, `goat2-engine-acp/src/agents/antigravity_flavor.rs:683`. `a_turn_forks_at_its_last_step_message` | GOAT sends the history to a new session, `goat2-host-core/src/core/actor/begin_run_helpers.rs:84`. `fork_portable_child_includes_ancestor_and_parent_answer` | Aside limit: neither the CLI nor Remote Control has a fork |
| Approvals | `agy_child_shell_approval_checks_the_same_sessions_raw_update`, `agy_cli_maps_permission_modes_onto_its_own` | Over Remote Control, `goat2-aside-acp/src/turn.rs:445`. `guard_over_remote_control_asks` | Aside limit: over the CLI, Guard denies without asking (`guard_over_the_cli_says_that_it_denies_without_asking`) |
| Remote host | `remote_thread_launch_and_task_create_over_pen2_peer_rpc`, the same code for every engine | The same when GOAT and Aside run on that machine | GOAT, not built: an Aside that GOAT drives on another machine (`ASIDE_HOST`) gets no turn id |
| Usage display | `goat2-engine-acp/src/usage_antigravity.rs:300`. `probe_antigravity_usage_matches_system_cli_and_isolated_storage_targets` | `goat2-engine-acp/src/probe_aside.rs:169`. `probe_instance_full_emits_aside_usage_snapshot_and_clears_when_unauthenticated` | None found |
| Longest tool call | 330 s, `goat2-acp-mcp-bridge/src/lib.rs:46` | 60 s, fixed in Aside's client | Aside limit: a longer `goat_run` or wait loses its answer |

Limits on turns at once: `aside-acp` has none (one lock for each session, no semaphore), and neither has the ACP engine for either
agent. `max_runs` (`crates/goat2-host-ports/src/core/sched.rs:409`, off by default) and the 32 running children for each parent count
for every engine. Two short file locks are shared by all sessions of one account: `sessions.json` is rewritten whole when a session is
saved. That costs time with many sessions and limits nothing.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/aside-concurrent-turn-mcp-identity` | everything here | see the pull request |

## Verification Proofs

Run on a Mac (macOS, arm64) on 2026-12-29. `6922174a3d` is the first complete version. `37e4b0e084` has the review fixes, and after it
only one line of a test and this file changed. A later commit adds the sentence on subagents in
`append_line`, its two tests and the notes here. The bridge tests with 2 and 8 turns and all of `goat2-aside-acp` ran again with it.

| Check | Result |
|---|---|
| Old code, before the change | The three failures above, reproduced |
| `mcp_aside_thread_bridge` at `37e4b0e084`: 2 and 8 turns, one and three accounts, wrong and old ids, restart, steer, wake | 22 passed |
| The same with 1000 turns, one account and three accounts, at `37e4b0e084` (`--ignored thousand`) | 2 passed, 638 s together |
| The MCP client code of the installed Aside, two turns and one outside conversation (`--ignored installed_aside`), before the merge of `goat2` | 1 passed |
| `goat2-aside-acp`, all tests, with the sentence on subagents | 164 passed |
| `goat2-host-mcp` library tests, after the review fixes | 616 passed, 10 failed (1) |
| `goat2-engine-acp`, `goat2-engine-api`, `goat2-host-api`, `goat2-host-ports`, all tests at `6922174a3d` | 4 failed (2), the others passed |
| `goat2-host-core`, `goat2-host-engines`, `goat2-host-mcp-dispatch`, all tests at `6922174a3d` | 1 failed (1), 2 failed (2), the others passed |
| `goat2-host`: `core_behaviour` | 398 passed, 4 failed (1), 2 failed (2) |
| `goat2-host`: `account_health`, `artifacts_mcp`, `board_mcp`, `code_mode`, `mcp_client_tokens`, `mcp_screen_run_token`, `plan_children`, `provider_accounts_mcp` | Passed |
| `cargo fmt`, Clippy with `-D warnings` on the ten changed crates, layers, ratchets, discipline against the merge base | Passed. No `.dSYM` |
| Web: i18n, typecheck, `AsideDetailsFields.test.tsx` | Passed |
| iOS: parity and localization tests, Light and Dark snapshots | 25 passed |
| Android: `AsideUxParityTest`, Light and Dark images | Passed. `Wave8FLocalizationCompletenessTest` failed (1): six languages lack 31 `secondary_ux` keys |

(1) Fails on `goat2` without this work too. Checked at `2123945b07` for `force_stop_answers_when_the_engine_never_stops` and for
`a_failed_run_start_fences_the_thread_and_input_is_refused_visibly`, `a_fenced_thread_refuses_a_queued_start_first`,
`a_fenced_thread_writes_no_withdrawal` and `restart_stale_sessions_keeps_a_session_with_a_running_subagent`. The ten are among the 16
`stdio_pool::teardown_tests`. They and the Android test were checked earlier the same day on a clean checkout of `goat2`.
(2) Failed once while other builds ran, and passed when run again on their own.

Review: Gemini 4 Hydrogen, independent. The first round found one P1. The answer to a steer, or to the prompt before it, let the held
start of an id out, and the rest of the id followed in the next chunk.
`the_answer_to_another_prompt_of_a_running_turn_lets_no_id_out` failed on that code and passes now.
The second round approved the change, with no P0 or P1. Its P2 is the last entry but one under Open Gaps.
The parity reviewer then approved the decisions with no P0 or P1 and asked for the sentence on subagents, its tests, the table row and
the release notes. The test on the task for a subagent fails when the removal of ids from tool inputs is switched off.

- NOT RUN: two Aside threads at once in the packaged app. The parity reviewer does it on a signed-in Mac after the Nightly.
- NOT RUN: real Aside turns of any kind, Linux and Windows, the full workspace suite, a simulator or an emulator.

## Open Gaps

- The model has to copy the id. Tests with a fake Aside show what happens when it is sent back. Only a live run shows how often a
  model leaves it out or gets it wrong, for example after Aside compacts a long turn. Then nothing goes to a wrong thread.
- An Aside that GOAT drives on another machine gets no id, also when the person names this machine by its device name. A Remote
  Control account without a chosen host uses the first one online. If that is another machine, its GOAT refuses the id (see Release notes).
- The id is visible in Aside's own transcript, and in the arguments of the `aside` process while a CLI turn runs. It selects a turn
  and stops working when the turn ends.
- `provider.list` answers `thread_not_found` to every outside client, although the list of allowed tools has it. This is older than this
  work and not changed here.
- No live run shows a native subagent of Aside or Antigravity calling a GOAT tool. An Aside subagent that works on after the turn
  has an id that no longer counts, and its calls are refused.
- No test covers the id of a start that waits for a sign-in link (`SigninPending`), or a call that comes while the start is still open.
- `aside-acp` follows open prompts by request id. A client that sends prompts without an id, or uses one id twice at once, could
  still see a split turn id. GOAT's own client does neither.
- An SSH or raw TCP tunnel that keeps the loopback `Host` and adds no header looks local, as before.
