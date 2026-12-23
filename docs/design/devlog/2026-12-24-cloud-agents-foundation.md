# Cloud agents foundation (Cloud-PR-1 of 5)

## Goal

One host surface for agents that run on a provider's cloud: which accounts can start one, whether an account can reach the
repository, and starting, reading and controlling a session. This change adds the contracts, the crate, the shared safety
code and the wiring. The five provider drivers follow in Cloud-PR-2 and Cloud-PR-3, the web interface in Cloud-PR-4, tools,
CLI and native apps in Cloud-PR-5.

Work class C4 (public contracts, peer contract, credentials, outbound requests). Branch
`feat/cloud-agents-pr1-foundation-contracts-acp` into `goat2`.

## Baseline & Audit Evidence

Baseline `f3d262c8ada`. Observed by reading code at that commit.

- `goat2-host-core` has no room: internal dependencies 34/34, `Inner` fields 50/50, `Inner` locks 19/20 (`scripts/ratchets.json`).
  `HostOptions` already carries six runtime ports the facade installs (`crates/goat2-host-core/src/core/host_options.rs:43-57`).
- `device_settings` is the closest existing frame: one closed frame with a tagged request, reads that run again on a repeat,
  changes that are keyed writes, and forwarding to another machine behind a mesh capability
  (`crates/goat2-host-core/src/core/commands/routing.rs:473`, `crates/goat2-host-peer/src/remote_settings.rs:208`).
- Accounts already have one selection path: `Providers::check_named_account` and `Providers::select_omitted_account`
  (`crates/goat2-host-engines/src/providers/account_start.rs:28,121`), both on top of `resolve_driver_account`.
- `apply_environment` already refuses `GROK_HOME`, `GROK_AUTH_PATH` and `GEMINI_HOME`
  (`crates/goat2-host-engines/src/providers/settings.rs:421-436`). `XDG_DATA_HOME` is open for every driver, and OpenCode reads it.
- The spec names `crates/goat2-host-forge/src/forge/native/http/fence.rs` as the IP fence. That file fences a credential that
  changed during a connect and checks no address. The shared address check is
  `crates/goat2-host-kit/src/channel_ssrf.rs` (`is_forbidden_ip`, `validate_resolved_addrs`), layer 1.
- Every ACP agent is offered protocol version 2 (`crates/goat2-engine-acp/src/engine/factory_handshake.rs:83`).
- `Providers::factory_for_start` (`crates/goat2-host-engines/src/providers/mod.rs:940`) already returns an account's `ProviderTarget`: its private
  home, its environment and its program. No second credential path is needed.

Plan audit round 1 (independent, `claude-opus-5-6`, 2026-12-24): FAIL, no P0, eight P1, nine P2. All P1 accepted. In P1 7 the request to choose
WebSocket and gRPC dependencies now was declined (decision 17). In P1 5 a named account at its limit stays allowed, as everywhere else in GOAT.
Round 2: NEAR-PASS, no P0, three P1 (the credential rule ran after the choice, the first Devin account was not recorded, an unknown start left no row),
all accepted before code. Both declined points were accepted by the auditor.

## Wiring (each new part and what reaches it)

| Layer | Part | Reached from |
|---|---|---|
| 0 | `goat2-contracts`: `cloud_agent.rs` types, `ClientFrame::CloudAgent`, `CommandValue.cloudAgent`, `host_status.cloudAgents` | generated TypeScript and schemas |
| 0 | `goat2-engine-acp`: `AcpFlavor::offered_protocol_version`, one retry with version 1, `devin_version` model option | every ACP handshake |
| 1 | `goat2-host-peer`: `cloud_agents/1`, the closed settings allowlist, thread-control trust | `/mesh/rpc` |
| 2 | `goat2-host-engines`: `XDG_DATA_HOME` refused for a Devin account and set by the host for an added one, one secret setting read by name | provider settings, `target_of` |
| 4 | `goat2-host-ports`: `CloudRuntimePort` | host-core, goat2-host-cloud |
| 5 | `goat2-host-core`: `HostOptions.cloud_runtime`, read and write command arms, remote surface | `cloud_agent` command |
| 5 | `goat2-host-ws`: phone policy, machine forwarding, peer execution, `cloudAgents` status | WebSocket |
| 6 | `goat2-host-cloud`: `CloudRuntimeDispatch`, accounts, preflight cache, session book, redaction, URL and address checks, wake policy, lifecycle, driver trait, five driver modules | the port |
| 8 | `goat2-host`: installs `CloudRuntimeDispatch`, re-exports `cloud` | `server.rs` |

Sites that compile without the new frame and fail at run time, so each has a test:

| Site | What it decides |
|---|---|
| `goat2-host-core/src/core/commands/helpers.rs` `runs_off_the_command_lock` | a provider call never holds the command lock |
| `goat2-host-core/src/core/commands/routing.rs` reserved reads | reads run again and are never replayed |
| `goat2-host-core/src/core/commands/admission.rs` `unknown_on_drop` | a dropped start answers unknown |
| `goat2-host-core/src/mcp/remote_dispatch/ui_panel.rs` surface | an older machine is refused before anything is sent |
| `goat2-host-ports/src/core/command_receipts.rs` durable, reserved, unknown text | a restart never starts a second session |
| `goat2-host-peer/src/remote_settings.rs` allowlist, target, clear, trust, mutating | forwarding, one hop, trust, unknown outcome |
| `goat2-host-peer` capability list, client flag, hello | the capability |
| `goat2-host-ws/src/ws/remote_settings.rs` frame test and request id list | forwarding from the window |
| `goat2-host-ws/src/ws_remote/remote_settings.rs` key scope and execution | two machines never share a request key |
| `goat2-client-core` gate and contract tables, `packages/goat2-client/src/remoteCommandGates.ts` | client parity |

Host-core budget: 36 lines added, 30 removed, net 6 of 40. The text of an unknown outcome now has one home in `command_receipts.rs`.

## Decisions

1. **One frame, `cloud_agent`, with a tagged `request`**: `overview`, `preflight`, `invalidatePreflight`, `sessions`, `session`,
   `spawn`, `control`. One frame means one phone decision, one parity row and one forwarding rule. The request is boxed.
   Requests are closed and bounded. Answers use open enums, so an older client keeps reading.
2. **Model slugs, VM presets, operating systems and effort levels are strings.** Provider ids in a request are a closed list.
   Wire names follow the existing `claudeCloud`, `cursorCloud`, `devinCloud` and add `grokCloud`, `codexCloud`, `antigravityCloud`.
3. **Overview, preflight, invalidate, sessions and session are reads.** They are never replayed from the receipt table. Spawn and
   control are durable keyed writes. Their outcome is stored as unknown before the provider is called, so a repeat after a restart answers unknown and
   never starts a second session. They run off the command lock. A refusal is a final receipt for its key. A person who tries again sends a new key.
4. **The machine that holds the account answers.** `machine` on the frame names it. That machine forwards nothing further. A machine
   without `cloud_agents/1` is refused as `remote_outdated` before anything is sent. Another machine needs thread-control trust there,
   for reads too, because an answer names repositories and accounts.
5. **Phones stay one hop.** `machine` present is `LocalUiOnly`. Everything else needs an owner phone (`OwnerScopes`): `orchestration:read` for reads and
   `orchestration:operate` for `spawn`, `control` and `invalidatePreflight`. A temporary web session sees nothing here, because an answer names
   accounts and repositories.
6. **Accounts are provider instances, and one resolver decides.** A named account must exist, belong to the provider, be turned on, be signed in
   (`check_signed_in`) and pass `check_named_account`. A person may name an account at its limit, as for a thread, because the limit may have
   ended. An omitted account is chosen by the same code as for a thread, among the accounts that hold the credential the provider takes, so a
   paused, closed or cooling one is never chosen. Antigravity accepts only an account with a stored Gemini API key and never its Google sign-in. The
   setting that keeps API keys out of the automatic choice does not apply there, because keys are all it can use.
   No account at all is refused as `connect`, so a client can offer to connect one.
7. **Preflight cache.** One slot per (holder machine, provider, account), with one answer per repository and branch inside it. One probe per slot
   at a time, and a second caller reads what the first stored. Accessible answers last 5 minutes, refusals 60 seconds, unknown ones are
   not stored. A failed probe backs off from 5 seconds up to 5 minutes, and `Retry-After` counts for at most 1 hour. The wait is kept apart from the
   answers: no invalidation ends it, only a moved `credentialGeneration` does. Window focus drops refusals. A manual refresh, a new sign-in and a 403
   drop every answer of the slot. The generation is read before and after a probe. An answer from a probe during which it moved, or
   during which the slot was invalidated, is not stored. Slots and answers are bounded.
8. **Siblings are probed only when the chosen account cannot reach every repository, or the client asks for alternatives.** At most four,
   only open accounts, within one deadline.
9. **Reads never wake a machine.** A driver call takes `CloudWakePolicy`. Every read passes `ReadOnlyCached`. Only a control that a person sent
   passes `AllowWake`, and a message to a sleeping session wakes it only with `allowWake: true`.
10. **Only a booting or running session has an active run.** The host applies this to every driver answer before it leaves the crate. States map to
    `ThreadStatus` as in the spec. An unknown state maps to idle without a run.
11. **Addresses.** API calls go only to a fixed HTTPS origin per provider, without redirects or a proxy, pinned to addresses that pass
    `validate_resolved_addrs`. Session pages are rebuilt from the checked id. A GitHub install page must be on `github.com` under `/apps/` or on
    the provider's own fixed host. A provider without a confirmed host has an empty list, so nothing is sent until its driver adds one.
12. **The drivers are declared and refuse.** Each of the five modules names its provider and its credential rule and answers `not_available`. `overview`
    says `available: false`. `host_status.cloudAgents` is sent only when this build has a working driver. It says nothing about accounts, so a machine
    without accounts still reaches another one. No client shows this surface before then. Cursor Cloud keeps its literal and has no driver here.
13. **Devin is offered protocol version 1. Everything else keeps 2.** An agent that refuses version 2 with `-32602` and names `info` or `protocolVersion`
    gets one more `initialize` with version 1 on the same connection. The highest accepted answer stays 2.
14. **`XDG_DATA_HOME` is refused for Devin accounts only, and the host sets it for an added one.** OpenCode and other agents keep it. A Devin account added
    while another exists gets a data folder in its own private home, which sign-in, checks, sessions and sign-out then share through `target_of`.
    The host marks the account when it is added (`ownDataHome`) and never works the mark out again, so removing the first account moves nothing.
    Accounts that exist before this change keep their place, so nobody is signed out. A value stored earlier stays in use until it is removed.
15. **No new `LogEvent`, `ThreadCard` field or host setting**, so the frozen format and settings access are untouched.
16. **A session book remembers sessions.** `<dataDir>/cloud/sessions.json` (this user only) keeps the owning account, the last state and the driver's stream
    position of the newest 500 sessions. It survives a restart, answers `sessions` by page, finds the account for `session` and `control`, and is what
    `ReadOnlyCached` reads. A session keeps its last state when its account is removed, because it may still cost money, but asking the provider
    about it or acting on it needs the account. A file that cannot be read fails the steps that need it and is left as it is. A start writes a `submitting` row with its account, repository and time
    before the provider is called. A timeout, a lost answer or a restart turns it into `unknown`, and `sessions` shows it with the provider's page, because
    the provider may be running it. A booting, running, waiting, submitting or unknown row is never dropped to make room.
17. **What a driver gets.** `CloudAgentDriver` has `provider`, `capabilities`, `credential_rule`, `probe_repos`, `spawn`, `read_session` and `control`. Each call
    receives a `DriverCall`: the account's `ProviderTarget` (program, environment, private home), one secret setting by name, its last state and stream
    position, one deadline for the whole request (20 seconds, below the 30 seconds of a peer call that start at the dial, and shared by sibling probes) and `CloudHttp`, which sends JSON and reads a stream by chunk over a pinned
    connection. Devin and Grok need the child process helpers of `goat2-engine-api` and `CloudHttp`. Antigravity needs `CloudHttp` and its key. Claude also
    needs a WebSocket and Codex gRPC over HTTP/2. Other crates already use both (`crates/goat2-host-channels/Cargo.toml:40`,
    `crates/goat2-pen-relay/Cargo.toml:40`), but turning on HTTP/2 in `reqwest` would change every HTTP client of the host. Cloud-PR-3 therefore adds
    them with the drivers that prove them, which also edits `goat2-host-cloud/Cargo.toml` and `Cargo.lock`. This departs from "driver files only". It uses the same pinned addresses from
    `cloud::net`. Cloud-PR-2 touches neither, so the two still share no file.
18. **Everything that leaves a driver is redacted once, in the dispatcher**, before the cache, the book, a receipt, a log line or an answer. The rules are the shared
    ruleset, every stored provider secret, and the secrets a driver read for this call, which it registers on the `DriverCall`.
19. **Codex pages use `https://chatgpt.com/codex/tasks/<id>`.** Grok has no confirmed page host, so its list is empty and the driver adds it. Antigravity has a
    home page and no page per session.
20. **Mobile bindings are untouched.** The Rust client gate knows `cloudAgents`, and the binding always passes false, because a phone never sends a step for
    another machine.
21. **Pausing an account ends new work only.** Its sessions run on at the provider and cost money, so reading and controlling them needs the account and its
    credential, and neither a pause nor turning the account off refuses it.
22. **Answers are ordered.** A control that answers after a later control changes nothing, and a read changes nothing when anything else changed the row
    meanwhile. A start whose answer names no session counts as unknown, because it could never be read or stopped.
23. **A remote's address loses its user info, query and fragment while the request is read**, so no credential in it reaches the request cache or another machine.
24. **Address checks cover GOAT's own requests.** A provider's program (`devin`, `grok`, `codex`, `agy`) opens its own connections.

## GOAT 1 behaviour

| GOAT 1 (`packages/contracts/src/cloudAgents.ts`, `cloudTask.ts`) | Here |
|---|---|
| Holder machine, credentials never leave it | kept (`machine`) |
| Run id and page checks, page rebuilt from the id | kept, Rust and TypeScript |
| Paging of the run list, pull request link | kept |
| Unknown start outcome, no second start | kept as `unknown_outcome` for the request key |
| Register and forget runs started elsewhere, `launchedBy`, tracking states | deferred to Cloud-PR-5 (tools) |
| Dry run, launch approval, completion webhook | deferred to Cloud-PR-5 |
| Whether local changes were included | deferred to Cloud-PR-4 with the handoff preview |
| Separate `succeeded` and `cancelled` states, `progress` and `summary` (`cloudTask.ts:11-14`) | not yet: the spec's states have none. Cloud-PR-2 adds states when a provider reports them, which older clients read |
| Filtering the run list by provider (`cloudAgents.ts:251`) | deferred to Cloud-PR-4 with the list |
| The command that repairs a sign-in (`cloudAgents.ts:108`) | not here. The answer of a refused account names the reason, and Cloud-PR-4 decides what the page shows |
| Least-loaded holder and hub default | dropped, the caller names the machine |
| One automatic retry | dropped, a start costs money |

## Work phases

| Phase | Scope | Proof |
|---|---|---|
| 1 ACP | version per flavor, retry, model option, environment | red then green tests in the two crates |
| 2 Contracts | types, frame, answer, status, codegen, fixtures, TypeScript literals and ids | contracts tests, Vitest |
| 3 Runtime | port, crate, accounts, cache, addresses, wake, lifecycle | crate tests with a scripted driver and paused time |
| 4 Wiring | host-core, peer, ws, facade, parity manifest | facade tests: local, phone, second machine |
| 5 Delivery | all gates, independent review, pull request | commands below |

## Tests

1. A Devin flavor offers 1, Grok, Claude and generic agents offer 2, a version 2 refusal is retried once, any other `-32602` is not retried.
2. `category: "model"` wins over `devin_version` in any order.
3. Two callers cause one probe. A cancelled probe does not block the next caller. Time, `Retry-After`, each invalidation reason,
   a moved `credentialGeneration`, an invalidation during a probe, the bounds.
4. A paused, foreign, signed-out, turned-off or unknown account is refused, a cooling one is never chosen, no account is refused as `connect`, and Antigravity never
   takes an account without an API key.
5. Refused addresses: http, user info, port, another host, a lookalike host, a private address, an IPv4-mapped one.
6. Reads carry `ReadOnlyCached`, a message to a sleeping session needs `allowWake`, no non-running state keeps a run.
7. Every request kind has a phone policy and a temporary web session is refused. An older machine is refused before anything is sent. A request with `machine` is
   refused by the second machine. A machine without thread-control trust is refused for every read.
8. Another command finishes while a start is blocked. A repeat after a restart in the middle of a start answers unknown and calls no driver. Two machines with one
   request key get two sessions.
   A start that times out or is cut by a restart leaves an `unknown` row. A closed peer stream does not cut a start.
9. A provider error that echoes its credential reaches no answer, cache, book or receipt.
10. A redirect is refused, and so is a name with one public and one private address. Two accounts and two machines never share an answer.
11. A second Devin account gets its own data folder in every launch, the first keeps its place.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/cloud-agents-pr1-foundation-contracts-acp` | this entry | in progress, base `f3d262c8ada` (2026-12-24) |

## Code Review

Round 1 (independent, `claude-opus-5-6`, commit `ca6da075451`): NEAR-PASS, no P0, one P1, ten P2. The P1 (a paused account blocked stopping its running sessions) is fixed with
decision 21. P2 fixed: order of controls, a start without an id, a credential cut in half before redaction, an account-wide 403 during a preflight, the port
check, credentials in a remote's address, file writes on async threads, the text of an unknown start, the Devin mark on import. P2 open: Antigravity's
automatic choice, below.

Round 2 (last, commit `63774614d8f`): PASS, no P0 or P1.

## Verification Proofs

Pending.

## Open Gaps

- An Antigravity account with a Gemini key is left out of the automatic choice while its Google sign-in is signed out or at its limit, or while the local
  program is missing or fails its check, although the key may work. Naming the account skips a limit but not a sign-in the provider closed. Cloud-PR-3 decides this
  with the driver. The change belongs in `goat2-host-engines`, outside the driver files.
- A session on an account that this host's provider policy forbids can still be woken, messaged or given a higher cost limit. Reading, sleeping and stopping should
  stay possible. Cloud-PR-2 should refuse the steps that add cost. No driver works before then, so the case cannot happen yet.
- No test covers `no_proxy`, because it needs a changed process environment.
- Rows of unknown sessions are never dropped, so the session file has no hard limit. A row whose session id is known settles when it is read again. One without an id stays until a later PR lets a person forget it.
- The API hosts of Devin and Codex and the `task_` id format are unproven until their drivers use them.

- The five drivers refuse until Cloud-PR-2 and Cloud-PR-3.
- No client sends `cloud_agent` until Cloud-PR-4 and Cloud-PR-5 (#7190).
- Two Devin accounts that a person pointed at one `XDG_DATA_HOME` before this change still share one sign-in. Cloud-PR-2 should refuse the second.
- Commands that Devin runs may inherit its `XDG_DATA_HOME`. Cloud-PR-2 checks this in its live test.
- `grok_sign_in::tests::timeout_kills_grandchild_process_group` can block forever when its 400 ms timeout ends before the child opens its pipe. It is
  older than this branch and was seen once here on a busy machine.
