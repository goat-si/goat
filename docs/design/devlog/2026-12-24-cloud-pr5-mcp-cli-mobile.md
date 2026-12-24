# Cloud agents: tools, CLI and native apps (Cloud-PR-5 of 5)

## Goal

Agents, the `goat2` command line and the native iOS and Android apps use the `cloud_agent` command of Cloud-PR-1. This change adds no
provider logic and no second runtime path. Work class C4 (public tools, actions that cost money, native bindings).

Branch `feat/cloud-agents-pr5-mcp-cli-mobile` into `goat2`, started at `2634dfb309` after Cloud-PR-1 (#7212) was merged. The plan was audited at
`dbd332c0b6`. The cloud runtime, dispatch, CLI and shared client crates are the same at both commits.

## Baseline, observed at that commit

- One frame, `ClientFrame::CloudAgent`, carries `overview`, `preflight`, `invalidatePreflight`, `sessions`, `session`, `spawn` and
  `control` (`crates/goat2-contracts/src/cloud_agent.rs`).
- `Host::command` runs it off the command lock, keeps a durable receipt per request key for `spawn` and `control`, and answers
  `unknown_outcome` after a restart (`crates/goat2-host/tests/cloud_agents.rs`).
- The runtime decides the wake policy of each step (`crates/goat2-host-cloud/src/cloud/dispatch.rs`, `wake_policy`). Reads never wake.
- The MCP router lists each path (`crates/goat2-host-mcp/src/mcp/extra_dispatch.rs`). An unlisted path answers `unknown_path`.
- `scripts/lib/mcp-catalog-codegen.ts` requires every catalog path in `MCP_CATALOG_GROUPS`, a test file of host-core.
- An owner phone may send `cloud_agent` without `machine` (`crates/goat2-host-ws/src/ws/phone_policy.rs`).
- `host_status.cloudAgents` is sent only when a provider driver works. None does before Cloud-PR-2 and Cloud-PR-3.

## Files outside the owned list

Approved by the coordinating thread on 2026-12-24, additive only.

| File | Change |
|---|---|
| `crates/goat2-host-core/src/core/instructions_catalog_groups_tests.rs` | one test-only group with the new paths, no production line |
| `crates/goat2-host-mcp/src/mcp/extra_dispatch.rs` | validate and route arms |
| `crates/goat2-host-ports/src/mcp/` | argument types and `is_approval_gated_write_path` entries |
| `crates/goat2-host-mcp/src/mcp/mod.rs` | one `cloud.` branch in `outcome_unknown` |
| `crates/goat2-host-mcp/src/mcp/tests/` | the new tools in the tests that list every path |
| `packages/shared/src/goatMcpToolPresentationBase.ts` | labels of the new tools |

The generator also rewrites its marked regions in the Antigravity, Claude and Pi engine allowlists.

## Decisions

1. **Tools call `Host::command`.** The dispatch crate builds a `ClientFrame::CloudAgent` and sends it. Receipts, the lock rule, the unknown outcome and
   redaction stay in one place. The dispatch crate does not hold a `CloudRuntimePort` of its own.
2. **Nine tools.**

   | Tool | Effect | Request |
   |---|---|---|
   | `cloud.capabilities` | read | `overview` |
   | `cloud.preflight` | read | `preflight` |
   | `cloud.status` | read | `session` with an id, `sessions` without one |
   | `cloud.start` | write | `spawn` |
   | `cloud.sleep` | write | `control.sleep` |
   | `cloud.wake` | write | `control.wake` |
   | `cloud.keep_awake` | write | `control.keepAwake`, or `cancelKeepAwake` with `enabled: false` |
   | `cloud.raise_budget` | write | `control.raiseBudgetAndResume` |
   | `cloud.stop` | destructive | `control.stop` |

3. **Waking is said out loud.** `cloud.wake` and `cloud.raise_budget` can start a sleeping machine and cost money. Both require `allowWake: true` and are
   refused as `would_wake` before a key is reserved without it. No read takes `allowWake`.
4. **Every write needs `clientRequestId`.** The host key is derived with `control::command_key` from the thread, the path and that id. An unknown outcome
   points to `cloud.status`.
5. **Approval.** All six writes join `is_approval_gated_write_path`. In approval-required mode `cloud.start`, `cloud.wake` and `cloud.raise_budget` ask for this exact
   call, with a digest of the arguments in the scope and no session-wide consent. The other three share one scope that a person can allow for the
   session. Full access runs without a question, as for every other write.
6. **Tools act on this machine only.** `hostRoutable` is false. Remote accounts stay with the window and the phone in this change.
7. **Answers carry no secret.** The runtime redacts, and the tool answer passes `redact_host_value` again. Tests plant a credential in an answer and an error.
8. **CLI.** `goat2 cloud capabilities | preflight | start | list | status | sleep | wake | keep-awake | raise-budget | stop`, each with `--json`. `wake` and
   `raise-budget` need `--allow-wake`. A write prints its request id when the outcome is unknown, and `--request-id` repeats it safely. The CLI parses
   arguments, sends the frame and prints the answer.
9. **Shared core.** `goat2-client-core/src/domains/cloud_agents/` owns the badge of each lifecycle, the actions a session offers with the reason when one is
   unavailable, the preflight summary and the request frames. The request builder has no way to make a read that wakes. An unknown lifecycle shows as
   unknown and offers only a refresh and the provider page. Words stay in the apps as message keys, so both platforms translate them.
10. **FFI.** Pure functions with a JSON envelope, like `project_connect_apps_json`. They hold no state and contain panics.
11. **Native apps.** A Cloud agents page in Settings lists sessions and opens one with its actions. The entry shows only for a connected machine that sends
    `cloudAgents: true`. Actions that cost money ask first. Swift and Kotlin hold only layout, words and transport. The JVM stand-in of Android is held to the
    same golden file as Rust.
    As built: the stand-in answers nothing, so a build without the Rust library offers no cloud agents. The page tests of both platforms take the core's
    answers from the golden file instead.
12. **Not in this change.** A tool to message a session, runs started elsewhere, completion webhooks, starting a session from a phone, and any web file.

## Tests

1. Each tool reaches the runtime with the expected request, through the router and a real host.
2. `cloud.status` and the other reads never produce a write or a wake. Missing or false `allowWake` calls no runtime.
3. The same key runs once, other arguments with that key are refused, and an unknown outcome is not repeated.
4. Approval-required mode opens a request and runs nothing. A changed argument needs a new approval.
5. A planted credential reaches no answer and no error.
6. Unknown fields, blank text, 17 repositories and a zero cost limit are refused.
7. CLI parsing and output for each command, and frames against a scripted host.
8. Golden file for every lifecycle, every action, unknown values and each preflight result, replayed in Rust, through FFI, in Swift and in Kotlin.
9. Page tests on both platforms, and Light and Dark screenshots with seeded sessions.

## Work phases

| Phase | Scope |
|---|---|
| 1 | shared core, golden file, FFI |
| 2 | tools: catalog, argument types, router, dispatch, approval |
| 3 | CLI |
| 4 | iOS and Android |
| 5 | all gates, independent review, pull request |

## Plan audit

Round 1 (independent, `claude-opus-5-6`, `dbd332c0b6`): NEAR-PASS, no P0, four P1, thirteen P2. All P1 accepted. These points replace the decisions above
where they differ.

| Finding | Resolution |
|---|---|
| P1-1 a refused write settles differently in the two key stores | The dispatch crate gives every definite refusal a code and reason that the router keeps as final, and says that a new attempt needs a new `clientRequestId`. `unknown_outcome` and `internal` stay unknown. No edit to `call_pipeline.rs` |
| P1-2 a repeated unknown start reads as not started | The `cloud.` branch in `outcome_unknown` says the step may have happened, names `cloud.status` and forbids a new id before that check |
| P1-3 the two automatic modes start paid sessions without asking | Paid steps ask in every mode except full access |
| P1-4 the CLI loses an unknown outcome | From the moment a write is sent, every failure without an answer is `unknown_outcome`, with `requestId` and the session id when known, in both output forms |
| P2-1 approval digest | It includes `clientRequestId`, so one approval covers one start |
| P2-2 saved state | `cloud.status` and `goat2 cloud status` take `refresh`, which asks the provider and never wakes |
| P2-3 shared consent | Stop and `enabled: true` for keep-awake ask per call. Sleep and ending keep-awake share the session scope |
| P2-4 full access without a person | Paid steps run directly only when a person stands behind the run, the rule of `bot.create`. A scheduled run asks |
| P2-5 any thread can control any session | Kept and stated in the tool guide. A session belongs to the machine's account, as in the window. Stop asks per call outside full access |
| P2-6 approval card | Provider, account, repositories and cost limit. Never the prompt. One fixed title per tool |
| P2-7 action availability | The core takes the session id and the capabilities. Stop stays offered for a state this version does not know |
| P2-8 phone timeouts | 30 seconds, and the same request id until there is a definite answer |
| P2-9 the flag on phones | A separate flag per machine. The gate for other machines stays false |
| P2-10 place in the apps | A row in the detail page of a machine, not a new page in the Settings list |
| P2-11 screenshots | Headless renders in Light and Dark, labelled headless |
| P2-12 long lists | The tool returns 20 sessions by default and shortens messages in a list |
| P2-13 panics | `catch_unwind` around each call, answered as an error envelope |

More tests from the audit: each refusal followed by a retry with the same key, and answers of every kind instead of one fixed answer. No test connects the
offered actions of the shared core to the real `CloudRuntimeDispatch`. The host checks every action again, so a difference shows as a refusal.

## Code review

Round 1 (independent, `claude-opus-5-6`, `395c683f25`): NEAR-PASS, no P0, one P1, three P2, four P3. All accepted and fixed.

| Finding | Resolution |
|---|---|
| P1 after an unknown outcome a phone sends the same id forever, and the host only repeats "unknown" | The shared core tells refused, unknown and lost apart. See round 2 for the final rule |
| P2 a refusal before the id is looked up released the id of an unanswered try | The core lists the refusals that say a step did not happen, and takes the outcome of the earlier try. A code it does not know is never one of them |
| P2 iOS could read a typed limit without the old one | The limit comes from the prompt the person agreed to |
| P2 unanswered steps were lost when a page closed, and Android showed old sessions | Unanswered steps are kept per computer for the life of the app. The page loads each time it opens and after a reconnect |
| P3 the iOS row did not follow the machine's status | It observes the flag |
| P3 the approval card could cut off the cost limit | Cost limit and machine size come first. Repositories show as host and path |
| P3 "Show more" counted a session twice | Both platforms count the merged list |
| P3 this file was out of date | Corrected |

Round 2 (same reviewer, `684f15d590`): NEAR-PASS, nothing blocking, two P2, three P3. All fixed in the next commits, which no further round reviewed.

| Finding | Resolution |
|---|---|
| P2 a held id could show an old success as a new one | After a held step succeeds, the phone refreshes the session and shows that |
| P2 the card did not name a repository given as an SSH address | It uses the runtime's own reader of addresses |
| P3 iOS kept an open page as it was after an ordinary reconnect | It loads again |
| P3 one settling rule for every step | A step that can cost money keeps its id until a good refresh at least 45 seconds after it was sent. A stop, a sleep and the end of keep-awake take a new id after a recorded unknown outcome, because doing them twice costs nothing |
| P3 an agent's value could look like a cost limit on the card | Only letters, digits and the marks of ids and addresses stay |

Known limit: unanswered steps live in memory. After the app restarts, a second wake of the same session can be sent while the first still takes effect.

## Verification proofs

Pending.
