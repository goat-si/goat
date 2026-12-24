# Devin and Grok cloud drivers (Cloud-PR-2 of 5)

## Goal

Replace the Devin and Grok stubs of [the cloud agents foundation](./2026-12-24-cloud-agents-foundation.md) with working drivers, refuse
steps that add cost on an account the host's provider policy forbids, and give agents a guide for cloud sessions.

Work class C4 (credentials, outbound requests, steps that cost money). Branch `feat/cloud-pr2-devin-grok` into `goat2`, base `2634dfb3092`.

## Baseline & Audit Evidence

Observed on 2026-12-24 with the official programs (`devin` 3000.17.20, `grok` 2.0.21) and the providers' public documentation. No provider
session was started.

Devin, over `devin acp --cloud --process-model=in-process`, protocol version 1:

- `session/new` answers a pending session with its options: `org_id`, `repos`, `persona_slug`, `devin_version`, `platform` (`linux`, `macos`,
  `windows`). A pending session is not in `session/list` and costs nothing. There is no option for the machine size or a GPU on this account.
- `repos` takes a comma-separated text. A repository the account cannot reach is dropped without an error, so the answer has to be compared.
- An unknown platform or model is refused with `-32602` and a text for people.
- `_cognition.ai/repos/list` needs `org_id` and answers `repos[].full_name`.
- `session/prompt` for a pending session was judged on a new connection without `session/load`: Devin refused its model, so no session started.
- `session/list` answers 50 rows a page with `sessionStatus`, `statusReason`, `finishedOutcome`, `keepAlive`, `sessionPRs` and the page address. The page
  address has the id without its `devin-` prefix.
- `_cognition.ai/session/sleep` and `_cognition.ai/session/stop` need `sessionId`. `_cognition.ai/session-spending-limit/set` needs `session_id` and
  `max_credits`, and refuses a pending session. No call to wake a session or to keep it awake was found. The documentation says a message wakes it.
- Credits are dollars on self-serve plans. Enterprise plans count ACUs. `devin auth status` prints `Enterprise: yes|no`.
- The free model is refused for sessions that are not started from Devin's own apps.

Grok, from its Cloud Agents API v1 reference:

- The API is `https://api.cursor.com/v1`. The page of an agent is `https://cursor.com/agents/<id>`, the same site Cursor uses, because Grok Build runs on it.
- It takes an API key from the dashboard. The browser sign-in of the `grok` program was refused with `401 Invalid User API Key`.
- `POST /v1/agents` takes an `agentId` from the client. The operating system and nested virtualization belong to a saved environment. A start that names
  an environment names no repository.
- There is no call for sleep, wake, keep awake, a cost limit or machine load.
- `GET /v1/repositories` allows 5 requests a minute and 30 an hour, and is always empty for a service account key.
- `_x.ai/cloud/repositories` answers `This Grok service can't list repos` in this version.

## Decisions

1. **A driver claims only what was seen or is documented.** Devin: steer, sleep and cost limit. No keep awake, no load. Grok: steer. No sleep, keep awake, cost limit
   or load. Missing parts of the brief are under Open Gaps.
2. **A start is never lost.** `DriverCall::started` writes the provider's session id and page into the row before the message that starts work is sent. Devin gives the id
   with the pending session, Grok takes one from GOAT. A driver answers `Refused`, `AccessRefused` or `RateLimited` only when nothing can run, and only then the row
   goes. Every other failure is `Unconfirmed` and keeps the row with its id, so a person can read and stop the session.
3. **Devin start.** Pending session, options, each answer compared with what was asked, then `started`, then the message. Any difference refuses the start before the
   message. The repositories are compared again in the last answer, because a later choice could drop one. The start counts once Devin answers the message or `session/list` shows the session.
4. **Devin cost limit.** Whole dollars, rounded down, never up. Below one dollar is refused. An account that is not clearly self-serve is refused, because its limit
   would count ACUs. This check and the rounding run for a start and for every raise. For a start:
   - The message is sent only while at least 10 seconds of the request are left. Otherwise nothing is started.
   - Setting the limit, and stopping the session when that fails, run in a task of their own that outlives the request and has 30 seconds.
   - The row shows a limit only after Devin accepted it. It no longer starts with the asked one.
   - When the connection ends or stops answering, the task connects once more before it gives up.
   - When the stop fails too, the row keeps the id, shows no limit and says that the session may run without one.
5. **Devin raise** checks the account, sets the limit and sends the message only after Devin accepted the limit.
6. **Devin wake** reads the state first and does nothing for a session that works. Otherwise it sends a short fixed message that asks Devin to wait, the documented way to
   wake a session.
7. **What counts as an accepted Devin message.** `session/prompt` answers when the turn ends, so it is not waited for. An error can also come from a turn that ran. It is
   a refusal only with a code of a message that was not taken, while Devin reported no work and `session/list` shows no change. After any other error the limit is
   still set and the outcome is unknown. For a session that
   did not work, a changed state in `session/list` is the proof, and without it the answer is `Unconfirmed`. For a session that worked already there is no proof to read, so
   the answer succeeds with the text that Devin has not confirmed the message. An error is never a success: its text is shown and the outcome is unknown. A row whose
   session may be waking up says so and no longer says that it sleeps.
   A stop or sleep is sent whatever `session/list` shows, unless the session ended for good, because the list can lag behind a message that just woke the session. A
   session that was not seen at work counts as stopped once the list shows it at rest for 4 seconds after the stop.
8. **One control at a time per session.** The dispatcher holds a lock per session for every control and reads the row again once it has it. A control waits at most
   8 seconds for it and is then refused as busy, before anything is sent. A start holds the turn too, and its task keeps it until the limit is settled. A stop or sleep
   that arrives is seen by the step before it, also when it gives up waiting: that step sends no more messages, and the task of a limit ends the session. A sleep the provider does not offer is
   refused before that and ends nothing. Reads take no lock.
9. **Reads use `session/list` only**, at most ten pages. `session/load` is never called, because it is not known whether it wakes a machine. A session that is not found
   is an unread answer and changes nothing.
10. **A message without `allowWake` reads the state first**, also when the stored state says that the session works. Devin takes it while the machine is on, so a person can
   answer a question. Grok does not tell whether a machine is on, so it takes it only while a run works.
11. **Devin repository check.** A pending session names the organization a start would use. `_cognition.ai/repos/list` answers its repositories. A missing one is
   `reauth_or_install_needed` with Devin's own settings page. Devin tells neither the visibility nor the reason of the access, so both stay unknown.
12. **Fields a driver cannot apply.** Machine size, GPU and effort are looked up in the options Devin offers the account, and one that is missing refuses the start with the
   offered ones in the text. Devin has no branch option, so the branch is added to the message as its first line. The title stays GOAT's own label for Devin.
13. **The Devin program** is the one the account's local sessions run, installed by GOAT or set by a person. `Providers::agent_command` asks the registry catalog for it and installs
   nothing. The program is offered no files and no terminal, every request it sends is refused, and it runs in an empty folder.
14. **`XDG_DATA_HOME` of a Devin account** reaches the Devin program and no command it asks GOAT to run. Terminals of local Devin sessions get it today
   (`crates/goat2-engine-acp/src/client_terminals.rs:428`), which this change ends in `engine/factory_start.rs`. Commands keep the person's own value.
15. **Grok key.** The account's `CURSOR_API_KEY` variable, the name the service documents for its programs. GOAT stores it as a secret. As every variable of the account it also reaches the
   local Grok program of that account. GOAT itself sends it to `api.cursor.com` only, and sends neither the xAI key nor the sign-in there. `CloudAgentDriver::credential_variable`
   names it, so the dispatcher shows an account without it as `credential_missing`, is never chosen, and is refused with what to do when it is named.
16. **Grok start** sends its own agent id with a time limit that leaves 5 seconds. After a lost answer the id is read once. Found is started. Everything else, a 404 included,
   stays unknown with its id.
17. **Grok message.** Without `allowWake` it is sent only as a steer to an agent whose run works. An answer `queued` means the run had just ended and the message starts
   the next one. That run cannot be told from one that somebody else started, so none is cancelled. The outcome is unknown and the text says to stop the session if
   that is not wanted. With `allowWake` it steers a working agent and starts a run otherwise.
18. **Grok stop** reads the newest run, cancels it and reads again, at most three times. It has stopped only when the agent is idle or archived. Otherwise the outcome is unknown.
   `409 run_not_cancellable` leads to another read and is no proof.
19. **Grok operating system and environment.** `vmPreset` names a saved environment. `operatingSystem` `windows` or `macos` picks a saved environment of that platform
   that holds exactly the asked repositories. Nothing suitable refuses the start. A branch cannot be combined with an environment.
20. **Grok repository check** is `GET /v1/repositories`. An empty list says nothing (service accounts always get one) and is `unknown_unverified`. The shared cache already obeys
   `Retry-After` and backs off, which covers the limit of 30 requests an hour.
21. **Grok stream.** Read only while a run works, for at most two seconds, from `Last-Event-ID`. Text is kept only as a whole message, which ends at a tool call or at the
   end of the run, and the stored position moves only there. So a credential is always redacted with the words around it. The row shows the latest message, not all of them.
22. **Policy.** `CloudAccounts::check_cost` refuses every control but sleep, stop and cancel keep awake on a forbidden account. A paused or turned-off account keeps
   decision 21 of the foundation.
23. **Skill** `cloud-agents`, loaded when a message names it, next to `genui`. Agents have no cloud tool before Cloud-PR-5. The guide says to look for one, to say so when there is
   none, and not to use a provider's program instead.

## Wiring

| Layer | Part | Reached from |
|---|---|---|
| Logic | `drivers/devin/{mod,acp,state}.rs`, `drivers/grok/{mod,api,state,stream}.rs` | `drivers::all()` |
| Logic | `goat2-engine-acp`: terminals of a Devin session without `XDG_DATA_HOME` | `terminal/create` of a local session |
| Host | `cloud/dispatch.rs`: cost check, lock per session, credential check, no limit before it holds | `cloud_agent` command |
| Host | `drivers/mod.rs`: `DriverCall::started`, `CloudAgentDriver::credential_variable` | both drivers, dispatcher |
| Host | `goat2-host-engines`: `RegistryAgents::installed_command`, `Providers::agent_command` | the port |
| Host | `goat2-host-ports`: `CloudAccounts::check_cost` and `agent_command` | dispatcher, Devin driver |
| Host | `cloud/urls.rs` Grok origin and page, Devin page without prefix | driver requests, session page |
| Host | `goat2-host-skills` `cloud_agents.rs` | `skill.list`, a message that names the skill |
| Client | `host_status.cloudAgents` turns true | Cloud-PR-4 and Cloud-PR-5 |

## Tests (each fails first)

1. Policy: every cost control refused on a forbidden account without a driver call. Sleep, stop and read pass. A turned-off account keeps all.
2. Lost starts: the row has the id before the message is sent. The request ends between message and limit and the limit still holds. A failed limit stops the session.
   A failed limit and a failed stop leave a row with the id, no limit and the text. A refusal of the message leaves no row.
3. A stop that arrives during a two-step message runs after it, and nothing is sent to the provider after the stop.
4. Devin against a scripted program: dropped repository, unknown size, limit rounding, ACU account at start and at raise, raise order, wake of a working session, message to a
   sleeping one, refused program requests, environment and path of the program, a registry account.
5. Devin states, including an unknown one, a session on the second page and one that is not listed.
6. Grok against a scripted API in the place of its HTTP client: start body, lost answer found and not found, environments, idle agent without `allowWake`, `queued` steer, run that ends before the
   cancel, a new run after the cancel, key never in an error, no key. A separate test
   covers the address, key header, body and time limit of a real request. No test covers the client's reading of a real response.
7. Grok stream: resume, expired position, an event split over chunks, `Bearer` and a private key split over two reads.
8. Addresses: Grok API host and page, no other host, Cursor unchanged.
9. A terminal of a local Devin session does not get the account's `XDG_DATA_HOME`, through the real engine factory and the mock agent.
10. Devin faults: a list that lags behind a wake, a connection that ends after the first message, a program that stops reading, a repository dropped by a later choice.
11. Skill: listed, loadable, can be turned off, under the size cap.

No test starts a driver of `drivers::all`, because a real one could start a paid session.

## Plan Audit

Round 1 (independent, `claude-opus-5-6`, 2026-12-24): FAIL, one P0, eight P1, seven P2. Accepted: the P0 and P1 2, 3, 4, 5, 7, 8 and 9, in decisions 2 to 21.
Finding 6 (the Grok key as a secret setting) is accepted in part. The coordinator chose the account variable, and a new secret setting has no page to enter it before
Cloud-PR-4. The wrong claim about where the key goes is corrected, and an account without a key is no longer shown as ready (decision 15).

Round 2 (last): NEAR-PASS, no P0, two P1, nine P2. Both P1 accepted before the code: an error answer to a Devin message is no proof that nothing runs (decision 7), and
the start belongs under the session's turn (decision 8). P2 open: see Open Gaps.

## Code Review

Round 1 (independent, `claude-opus-5-6`, 2026-12-24, at `5124cd2b953`): NEAR-PASS, no P0, one P1, seven P2. All eight accepted. The P1 was a stop of a Devin session that was
not sent while the list still showed the state before a wake.

Round 2 (last, at `7dcdc98fa1`): PASS, no P0 or P1. All eight findings of round 1 are closed. Four P2 are open and listed below.

## Open Gaps

- Whether a stop or sleep that reaches a sleeping Devin session has any effect on its machine was not checked, because that needs a paid session.
- A Devin stop that had to wait for another step can end as unknown although it worked, because too little of the request is left to see the session at rest for 4 seconds.
- A message to a working Devin session whose write fails is answered as not confirmed yet. It should be an unknown outcome.
- Two calls of 5 seconds without an answer end the attempt to set a Devin limit, and the session is stopped, although the 15 seconds may not be used up.
- That `installed_command` returns the variables a distribution adds, and no other variable of the host, has no positive test.
- Devin has no known call to keep a session awake, and shows no machine size or GPU option on the tested account. Grok's API has no sleep, wake, cost limit or load.
- A Grok steer that was accepted while a run worked starts the next run when that run ends first. The API has no way to prevent it.
- A Grok account whose browser sign-in ended is refused for a start although its key may work (`check_signed_in`, `goat2-host-engines`).
- Commands that Devin's own tools run on this machine, outside GOAT's terminals, may still get `XDG_DATA_HOME`. That needs a local Devin turn to check.
- When the host ends between the first message of a Devin session and its limit, the session runs without one. Its row keeps the id and is listed as unknown.
- Devin itself can pass `XDG_DATA_HOME` in the request for a terminal of a local session, and GOAT then sets it. It was not seen to do that.
- It was not checked whether `CURSOR_API_KEY` changes the sign-in or the billing of the account's local Grok sessions.
- The branch of a Devin start is only a request to the agent in its first message, while the row shows it as the branch of the session until Devin reports another.
- The message of a working Grok agent is the latest one. Earlier ones are on its page.
- Two Devin accounts that a person pointed at one `XDG_DATA_HOME` before the foundation still share one sign-in.

## Verification Proofs

- Each fix and guard was taken out once and its test failed: 12 before review round 1 (policy, id before the message, limit after the request ended, stop after a failed
  limit, message after a stop, kinds of Devin errors, wake state, Grok wake and start, lost Grok start, repeated Grok stop, stream boundary, limit unit) and 8 after it (stop with
  a lagging list, row after an unknown wake, second connection, repositories in the last answer, bounded write, error text, unsupported sleep, terminal variables).
- The results of the full check on the final commit are in the description of the pull request.
- NOT RUN: a start, message, sleep, stop or limit on a real Devin session, because it costs money on the tested account.
- NOT RUN: any call to the Grok API with a valid key, because the account has none.
- NOT RUN: the drivers on Windows and Linux.
