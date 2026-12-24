# Grok Cloud with a Grok sign-in, and account admission of the five cloud drivers

## Goal

A Grok account that is signed in to GOAT runs Grok cloud agents without a `CURSOR_API_KEY`. An account with that key keeps the Cloud Agents API and everything it can do. The other four drivers take the accounts GOAT
already has signed in, and an account that cannot work says why.

Work class C4 (credentials, child processes, steps that cost money, an additive wire field). Branch `fix/grok-cloud-oauth-accounts` into `goat2`, base `a372950d354`. Follows
[Cloud-PR-2](./2026-12-24-cloud-pr2-devin-grok.md) and [Cloud-PR-3](./2026-12-24-cloud-pr3-codex-claude-antigravity.md).

## Baseline & Audit Evidence

Read at `a372950d354`:

- `crates/goat2-host-cloud/src/drivers/grok/mod.rs:240` names `CURSOR_API_KEY` as the only credential, so `cloud/dispatch.rs:275` answers `credential_missing` for every signed-in account.
- `Providers::cloud_target` (`crates/goat2-host-engines/src/providers/cloud_accounts.rs:219`) names no `GROK_HOME`. GOAT keeps each account's sign-in in a slot of its own (`grok_slots.rs`), and only the engine pins it.
- `capabilities` is one value per provider, and the web and phone clients offer Stop for every provider that is available.

Observed on 2026-12-24 with the official program `grok` 2.0.21 (checksum verified), signed out, on Linux:

| What | Result |
|---|---|
| `grok cloud --help` | `list`, `get`, `send`, `transcript`. The same in 2.0.25 |
| `grok cloud send --help` | `--session` names a session **of this machine** to hand over. Without it `--message` starts a fresh agent. `--model`, `--push`, `--format`. No effort, environment, system or title |
| the same | "Runs inside a git repository whose branch is on the remote. Local changes are pushed on a temporary `cursor/cloud-agent-*` branch." |
| any `grok cloud` command | exit code 1, "Error: Not logged in. Run `grok login`." |
| `grok agent stdio` | advertises no cloud method. `x.ai/cloud/status`, `agents`, `agent` and `stop` are "Method not found", `repositories` and `projects` answer that this service cannot list them |
| `grok env --help` | manages saved environments. `grok cloud send` cannot name one |
| a custom backend address | refused without an organization's permission, so no mock backend was used |

Reported by the coordinator from a signed-in Mac with 2.0.21 and without the key, read-only:

- `grok cloud list --format json` prints one JSON object per line. `get` prints one object with the same 17 keys: `bcId`, `status`, `source`, `name`, `repoUrl`, `branchName`, `prUrl`, `createdAtMs`, `updatedAtMs`, `isArchived`,
  `isKilled`, `linesAdded`, `linesRemoved`, `filesChanged`, `modelName`, `workflowId`, `agentSessionId`. Observed `status`: `FINISHED`, `ERROR`. The help also names running, creating, expired and archived.
- `get` with an unknown id: exit code 1, nothing on stdout, "Cloud agent not found: <id>" on stderr.
- `transcript --stdout` prints lines of `{"role": "user"|"assistant"|"tool", "message": {"content": [{"type": "text", "text": ...}]}}`. A small one took 2.8 s, a large one gave nothing in 10 s.
- `grok cloud send` was not run. Its JSON output is not known.

Antigravity, observed with `agy` 1.6.4 and an account signed in to GOAT with Google:

| What | Result |
|---|---|
| `agy --remote-agent --print`, also with `stream-json` and `--conversation` | "--remote-agent does not support --print yet" |
| `agy --remote-agent --hub` | "--remote-agent cannot be used with --hub" |
| `agy --remote-agent acp`, one turn that prints a file of this machine and its kernel version | the flag is accepted and ignored: **the turn ran on this machine**, as without the flag |
| `agy --remote-agent` | a full-screen terminal program |

## Decisions

1. **The account decides the way.** With `CURSOR_API_KEY` in its variables: the API, unchanged. Otherwise, with a signed-in Grok Build slot: the documented `grok cloud` commands. Otherwise `credential_missing`, with
   both ways to fix it in the text. No private or undocumented call is used.
2. **The host pins the slot.** `cloud_target` puts `GROK_HOME` and the slot's variables of exactly this instance into the target, by the rules of a thread's launch (`scrub_and_pin_env_map`, `ensure_slot_home`). It does so only for the
   unified slot and only when that is signed in: by its record or sign-in file, or by the last check of the program in that slot. This reads and changes no folder. A stored `GROK_HOME` is dropped first. An account
   that names no program runs the one its last check ran, so `GOAT2_GROK_BIN` and a broken entry in the search path are covered too. The legacy subscription slot is an xAI sign-in for another service and stays without. The driver never runs
   `grok` without a `GROK_HOME` from the target, so the terminal's own `~/.grok` or another account is never used.
3. **What the child inherits.** The provider keys of the environment, and every inherited `GROK_*`, `CURSOR_*`, `XAI_*`, `AGENT_CLI_*`, `OCX_*`, `OPENCODEX_*` and `GIT_*` variable are removed, because a sign-in variable wins over the slot. Then the account's own variables are set.
   `GROK_CLOUD_AGENTS`, which turns cloud agents off, stays. The program's updater is off.
4. **An old program never gets a cloud command.** Older versions took an unknown word for a prompt and ran a paid turn (#6207). Before any other command, `grok cloud send --help` has to answer with the usage of that command, whatever the program's file is called. Help never runs a turn.
5. **A start works from an empty, clean checkout that GOAT makes.** A private folder gets `git clone --depth 1 --filter=blob:none --no-checkout` of the one branch, a sparse checkout that matches nothing (a random name), a `git checkout`, and no hooks or templates. So no file of the repository lands on this machine,
   `git status` is clean and there is nothing to push. `remote.origin.pushurl` leads nowhere, so a push to `origin` fails. Git may ask nobody anything. `--push` is never passed. Git uses this machine's own sign-in without a prompt, which also reaches
   private repositories. The checkout has to be on the asked branch, or nothing starts.
6. **What a start takes:** exactly one repository, any branch on GitHub, a model, a task of at most 100 KiB (30 KiB on Windows, where a command line is short). An effort, a machine, another system than Linux and any other start are refused before anything runs. An account in Private Inference mode is not offered at all without a key.
7. **A start outlives its request, its preparation does not.** The help check and the checkout run in the request and leave it 8 s. A slower one is refused, with no row. Then `may_send` is asked, and the program runs in a task of its own with 60 s. Its output is read
   as it comes, so an id counts while the program stays open. The task writes the id with `booting` first and asks `get` then. It holds the session's turn until the outcome is written. After a request that ended earlier the row gets the id, or `failed` with the
   reason when nothing started. The guard for unanswered starts marks only a row that nobody settled.
8. **Reading the answer of `send`,** whose format is not proven: from JSON the value of `bcId`, `id` or `agentId`, or the id in an address of an agent's page. From text only the id that follows the program's own sentences ("Cloud agent started:", "The cloud agent started as", "The
   cloud agent may have started as"). An id that the task contains does not count, and two different ids are none. Exit code 0 with one id is a start. `get` then reads its state. Any sentence with "may have" is an unknown outcome, with its id when there is one.
9. **Nothing started** only on the program's own whole sentences that say so (not signed in, no such branch, model not allowed, cloud agents off, "The cloud agent didn't start"), when the task does not contain them and no "may have" is there. They have to be the last line
   it printed, because it can say that it is not signed in, renew its sign-in and go on. An id rules a refusal out. Everything else is unknown and keeps the row. Program output is never answered as it is, except the agent's own words and names, which the dispatcher redacts.
10. **Reading** is `get`, at most 8 s. RUNNING, CREATING, FINISHED (with a pull request: ready), ERROR, EXPIRED, archived and unknown values map as for the API. The title a person gave stays. An answer about another id is none.
11. **The last message** comes from `transcript --stdout`, at most 6 s and never more than half of what is left. It is read only when `updatedAtMs` changed. While the agent works, the last line is left out because it can be half a message, and a credential in it would be cut. A
    transcript that stalls, fails or is longer than 16 MiB leaves the state as it is and says that the message is on the page. It is not tried again until the agent changes.
12. **Capabilities belong to the account.** `CloudAgentAccountAccess.capabilities` is set when an account can do something else than the provider's entry. `CloudAgentCapabilities` gets `send` and `stop`, absent means yes, so older clients and hosts keep
    their meaning. With a sign-in Grok has `steer`, `send` and `stop` false and Linux only. Claude, which cannot stop, says so too.
13. **Send and stop are refused before the session's turn,** so a stop that cannot work ends no other step, and neither waits for one. The text names `CURSOR_API_KEY` and the session's page. Web and phones offer neither.
14. **Repositories.** With a sign-in the anonymous check of PR 3 is used: a missing branch is `branch_not_on_remote`, everything else `unknown_unverified` with Grok's integrations page. That an agent once worked on a repository is no proof for today.
15. **Antigravity stays on the Gemini key.** The only thing `--remote-agent` runs remotely is a full-screen program without readable state, stop or a choice of repository. Its account keeps `credential_missing`, which is correct.
16. **`goat2-host-core` gets no line.**

## Files

| File | Change |
|---|---|
| `goat2-contracts/src/cloud_agent.rs`, generated types and schemas | decision 12 |
| `goat2-host-engines/src/providers/cloud_accounts.rs` | decision 2 |
| `goat2-host-cloud/src/drivers/mod.rs`, `cloud/dispatch.rs` | `missing` in place of `credential_variable`, `capabilities_of`, decision 13. Asked only for a driver whose answer depends on the account |
| `cloud/sessions.rs` | the guard of decision 7 |
| `drivers/grok/mod.rs` | picks the way |
| `drivers/grok/program.rs` | environment, version check, `get`, `transcript` |
| `drivers/grok/send.rs` | checkout, start, reading of the answer |
| `drivers/codex/cli.rs` | output limit as a parameter, and whether it was reached |
| `goat2-client-core` `cloud_agents`, `apps/web/src/cloud-agents` | capabilities of the account, no Send or Stop where there is none, text of a Grok account without either way |
| `goat2-host-skills` `cloud_agents.rs`, `goat2-host-mcp-catalog` `cloud.json` | the guide for agents |

## Tests (each fails without its change)

1. Admission, with the real `Providers`: signed-in default accounts of all five drivers, a Devin instance named as the app names it, two Grok accounts with different slots, a signed-out one, one with only an xAI key, a legacy slot, a slot behind a symbolic link.
2. Dispatcher: a Grok account without a key is ready and chosen, one with neither way is refused with both named, capabilities per account, Stop and Send refused without taking the turn.
3. A scripted `grok` and a real `git` against a local repository: arguments, `GROK_HOME` of each of two accounts, inherited sign-in variables gone, clean and empty checkout at the asked branch, push impossible, missing branch, every refusal without a call of `send`.
4. Outcomes of `send`: JSON in each accepted form, text, a "may have" with id, an id from the task, two ids, silence, a request that ends first, an old program that takes the words for a prompt.
5. Reading: every state, another id, not found, signed out, no answer, a stalled transcript, a half last line, a credential in a message, no second read of an unchanged agent.
6. The API with a key: all tests of PR 2 unchanged.
7. Clients: the shared phone fixture and the web rules.

## Account admission of the five drivers

| Driver | Account that GOAT signed in | Result of the audit |
|---|---|---|
| Codex | ChatGPT sign-in | accepted before, unchanged |
| Claude | claude.ai sign-in | accepted before, unchanged |
| Devin | registry instance, also with the id the app gives it | accepted before, unchanged |
| Grok | Grok Build sign-in | was refused for the missing key. Fixed here |
| Antigravity | Google sign-in | `credential_missing` is right: its cloud takes a Gemini key only (decision 15) |

The only wrong refusal was Grok's, and it came from the driver and not from `Providers`. The first test of item 1 holds the five results.

## Plan audit

Independent, `claude-opus-5-6`, before the driver was written: NEAR-PASS, no P0, three P1, eight P2, all accepted. The P1: the guard for unanswered starts overwrote a confirmed start, an id was lost when the program did not exit, and the
steps before `send` had no time budget. Of the P2, a clone without `git checkout` lists every file as deleted, which Grok would have pushed.

## Code review

Independent, `claude-opus-5-6`, at `f3dc274ca1`: NEAR-PASS, no P0 or P1, eight P2, all fixed. A check of the fixes at `b01e0e8066`: PASS, two P2, fixed in `c10c6d6740`. The most important: a refusal counted anywhere in the output, so a start that went on after "Not logged in" could have lost its row.

## Verification Proofs

- Red first: the two tests of the slot failed on the old `cloud_target` (no `GROK_HOME`).
- Each guard of the driver was taken out once and its test failed, 21 in all. Three were not caught at first (dead push address, transcript limit, answer about another agent). Their tests were tightened and catch them now.
- The tests with a scripted program passed 50 of 50 runs with every processor busy.
- In the real page, Light and Dark (`apps/web/e2e/cloud-agents.spec.ts`): an account without either way names both, and a session of a signed-in account offers no message and no stop.
- The clone sequence against a public repository on GitHub gave an empty folder, a clean status and the asked branch in under a second.
- The results of the full check on the final commit are in the description of the pull request.
- NOT RUN: `grok cloud send` with a signed-in account, because it starts a paid agent.
- NOT RUN: the finished driver on macOS or Windows.

## Open Gaps

- The format of `send --format json`, and that the program accepts the empty checkout, are not proven. Both fail closed: an unknown outcome that keeps the row, or a refusal. The first live start should check them.
- With a sign-in GOAT cannot message or stop an agent, because the program has no command for it. Its page or a key can.
- A task is visible in this machine's process list while the start runs, because the program takes it only as an argument.
- An account with a key whose Grok sign-in ended is still refused for a start, as before (Cloud-PR-2).
- A Codex account that runs on an API key is shown as ready, although its cloud needs a ChatGPT sign-in. The start is refused by the program. Not changed here.
- A state from `list` is not used: an agent that once worked on a repository is no proof of access today, and an agent that started at the same time cannot be told from a lost start.
