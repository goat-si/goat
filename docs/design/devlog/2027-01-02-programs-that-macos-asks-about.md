# Programs that macOS asks a person about

## Goal

GOAT's own checks, and starts that nobody asks for, no longer bring up macOS's question about a downloaded program ("... is an app downloaded from the Internet. Are you sure you want to open it?") on the screen of a Mac. A person who starts the provider still gets the question, because answering it is the only way on. The starts that can still bring it up by themselves are listed under Open Gaps.

## Baseline & Audit Evidence

- Observed on 2027-01-01 on a Mac that nobody was sitting at: the question about a provider's program was open on its screen, and the processes that had asked for it were waiting behind it.
- Observed: a download carries the extended attribute `com.apple.quarantine`. Its first field is a hexadecimal number, and bit `0x40` is set once a person has allowed the file. For a program inside an app, macOS asks about the app.
- Observed on 2027-01-02: a person answered the question for that program. Its mark went from `0181` to `01c1`, and the waiting processes were gone.
- #8322 (in goat2 since `344167fc439`) taught the version checks of the updater to leave such a program alone. The checks of the providers, the sign-in checks of the image tools, the list of Codex hooks, account moves, background texts, routines, webhooks, app events, team steps and the threads that agents start still opened it.
- GOAT 1 at `064e2b2814d` has the same fault. Its provider checks start the program without a look at the mark (`apps/server/src/provider/CodexProvider.ts:631`, `packages/provider-grok/src/server/status.ts:451`). Only after a failed start of OpenCode does it name the mark, and it advises to remove it (`packages/provider-opencode/src/server/probeFailure.ts:119`). GOAT 2 differs on purpose.

## Decisions

1. **GOAT only reads the mark of a provider's program.** It never changes or removes it. The answer belongs to the person and to macOS.
2. **No mark, or one that cannot be read, changes nothing.** The same goes for a script, because macOS opens its interpreter, and for a Mac whose Gatekeeper is switched off.
3. **The row is a warning.** Clients start nothing from a row in error, and a person may start this one. Its text says how the question comes up and what to press.
4. **The line runs between starts that somebody asks for and starts that happen by themselves.** A message, a sign-in and "Run now" go through. Timed routines, webhooks, app events, team steps, and threads that agents open with `task.create` or `thread.launch` do not.
5. **Such a start looks at the program itself** (`Providers::check_not_held`), because a host that has just started has no row yet and a row can be a minute old. Account moves, background texts and the bot model policy read the row.
6. **The look ends after five seconds** and then counts as "not held". It runs off the async workers as a whole, because the search for the program reads files, too. A volume that no longer answers would otherwise stop the app events of every routine.
7. **What waits comes back.** Timed routines look again after about two minutes each time, or later when they had failed for reasons of their own before. App events are tried every 30 seconds, and a webhook delivery is tried until 15 minutes after its arrival (`maxDeliveryAgeMinutes` of the routine replaces that). The time counts from the arrival, so that a long wait cannot fill the outbox that all webhooks share.
8. **A refusal does not count as a failure of the routine, and the same one is recorded once.** goat2 switches a routine off after ten failures in a row (#8351). An open question would have done that after about forty minutes to a routine that runs every five minutes, and to a daily one after about eight hours. Each of them would have stayed off after the answer.

## Active Branches/SHAs

| Branch | Scope | Tip (2027-01-02) |
|---|---|---|
| `fix/provider-checks-macos-asks` | the whole change | code `24b6acf8141`, merged with goat2 `fea9a0d3897` in `c0bea27fb4a`, a shorter test helper in `7e215ccf840`, merged with goat2 `00ecf8fbd6b` in `41306744a31`, the cases moved in `f7a9b86546a`, the refusal that does not count in `e5c606e2e9c`, and this entry on top |

## Verification Proofs

### On a real host

A debug host at `24b6acf8141` on macOS 27.0 with a scratch data folder. Its only provider was a dummy program that carried the mark of a download and that no Mac can run, because its header names another processor.

| Moment | What the host said about the provider |
|---|---|
| 0.9 s after the start | A warning: macOS asks before it opens this program, and what to do |
| After "check again" | The same. The mark was unchanged |
| 59 s after the mark was set as an answer sets it | An error: the program cannot run on this processor. So GOAT looked again by itself, and only now tried to start it. The mark was unchanged |

### Tests and builds

| System | Commit | What | Result |
|---|---|---|---|
| Linux | `bfa1b8bd6ea` | Clippy for the whole workspace with all targets, and for the 15 changed crates without the features that only tests switch on | No findings |
| Linux | `24b6acf8141` | Clippy for `goat2-host-engines`, `-scheduler` and `-mcp-dispatch` | No findings |
| Linux | `24b6acf8141` | `--lib` of `goat2-host-engines`, `-scheduler`, `-ports` and `-mcp-dispatch`, and `goat2-host` with `remote_dispatch_pen2` (start_accounts) and `core_behaviour` (provider) | 2,571 passed, 0 failed |
| Linux | `c0bea27fb4a` | Clippy for `goat2-host-engines`, `-scheduler`, `-ports` and `-mcp-dispatch`, and `--lib` of the last two, because goat2 changed them, too | No findings, 1,803 passed, 0 failed |
| Linux | `7e215ccf840` | Clippy and `--lib` of `goat2-host-scheduler` | No findings, 211 passed, 0 failed |
| Linux | `2d34d7dc4d8` | `goat2-host-media-gen`, and the changed parts of `goat2-host-service`, `-bot`, `-cli` and `goat2-engine-codex` | 402 passed. One test of `host_prepare` failed once in the whole run and passed three times alone, see below |
| Linux | `5a13ee054ea` and `376350b8ca4` | `--lib` of the six engine crates | 2,831 passed |
| Linux | `a6cecd01f58` | `goat2-engine-claude` with `cli_path`. The crate has not changed since | 7 passed |
| macOS 27.0 | `2d34d7dc4d8` | Clippy for the 15 changed crates, `--lib` of 14 crates, and four integration programs, three of them with changed cases | No findings, 6,754 passed, 15 failed, see below |
| macOS 27.0 | `24b6acf8141` | `--lib` of `goat2-host-engines` and `-scheduler`, and `remote_dispatch_pen2` (start_accounts) | 737 passed, 0 failed |
| macOS 27.0 | `e5c606e2e9c` | Clippy for `goat2-host-ports` and `-scheduler`, `--lib` of `-scheduler`, and `scheduled_tasks` of `-ports` | No findings, 214 and 139 passed, 0 failed |

- **The 15 on macOS.** Ten tests of `goat2-host-mcp-dispatch` cannot pass in the temporary folder that macOS gives. The same ten failed there at goat2 `344167fc439`, and they pass in `/private/tmp`. Four tests read the priority of a process and failed because the whole run had a lowered one. They pass without it. The last was the case of this change about app events, which was wrong and is repaired in `24b6acf8141`.
- **The one on Linux.** `an_unset_port_probe_finds_the_host_running_behind_the_data_folder` failed once in a whole run of `host_prepare` and passed three times alone. At `24b6acf8141` it passed in 80 of 80 whole runs, 40 of them beside 16 busy loops. Its cause is not known. The test asks a real small server with a limit of three seconds, and this change touches only an import in that code.
- **Load.** The three new tests of routines, webhooks and app events ran 50 rounds each beside 16 busy loops on Linux at `24b6acf8141`. All 150 passed, and the longest round took 7.3 s. At `e5c606e2e9c` they ran 50 rounds each beside 8 busy loops on macOS. All 150 passed, and the longest took 0.9 s.
- **Each part is needed.** Fourteen parts were taken out one at a time on Linux at `24b6acf8141`, and each time a test failed. They are the check before a routine, a webhook or an app event starts, the one before the filter model of a webhook, the ones for bots without the model policy and for team steps, the ones before a thread that an agent starts here and on another machine, the look at the program in place of its row, the held row, the image tools, the wait of a webhook delivery and of an app event, the time that counts from the arrival, the separate record of a refusal, and the rule that the same refusal is recorded once. The same was done at `b259619bedd` for the checks of Codex and of the ACP agents, and at `e5c606e2e9c` on macOS for the single record and for the refusal that does not count. On the merged code without either (`f7a9b86546a`), none of the three timed routines in the case had a next run after the tenth refusal.
- **The limit of five seconds.** With a look that never ends, and with a search for the program that hangs, a start went on after 5.0 s. Without the limit the first had not gone on after 40 s, when the run was ended, and the second took the whole 20 s of the test's sleep.
- **A test that failed by itself.** `muse_pin_auth_protocol_and_post_init_failures_are_terminal` failed in 30 of 100 rounds under load, because its fake answered twice. With the repaired fake it passed in 100 of 100.
- **Review.** Seven rounds by one independent reviewer, read by commit. The first failed on two starts that had been left out (routines and webhooks of bots, and threads that agents start on other machines). The other six passed. The last two read the change after the merge with #8351. The findings are fixed or named under Open Gaps.
- NOT RUN: the tests of `goat2-host-worktree` on Linux. They are in the macOS run, and the change there is one condition.

## Open Gaps

- **Starts that still go through and can bring the question up.** A start in a thread that exists already, and a start that somebody asks for. Examples are a message from a person or an agent, "Run now", the result of a child thread, the next round of a review, a bot that wakes up by itself, and a thread that goes on after a usage limit. A message from Slack, Telegram or Discord to a bot counts as well while the bot model policy is off.
- Account moves, background texts and the bot model policy read the last row, which can be a minute old.
- Background texts of ACP agents can still reach a later copy of the program on the PATH.
- Events of MCP servers are not kept while the question is open. The first one that is lost has a record at the routine, the others only a warning in the log.
- With the bot model policy on, an open question can still switch off the routines of a bot or a team when no other model of the bot can run. The rule of the bot then refuses the turn, and that counts as a failure.
- Cloud tasks, and programs that a script around the provider starts, are not covered.
- A new chat with a provider that GOAT has never seen ready is not possible in the window while the question is open, because the list has no models for it yet.
- While the provider for background texts is held back, titles and commit texts come from another ready provider, and fail when there is none.
- With the bot model policy on, a message to a bot whose provider is held back does not name macOS.
- `goat2 schedule run` in Terminal counts as a start by itself and still answers "triggered".
- The text of the row has no translation.
- The checks look at later copies of a program, and at the image tools, on an async worker. If `spctl` hangs, each such look can block its worker for up to two seconds.
- If macOS let a program run without changing its mark, GOAT would go on leaving it alone. Nobody has seen that.
- NOT RUN: GOAT's next look after a real answer. The real host was shown an answer by writing the mark of the dummy program.
- NOT RUN: the later tries of a timed routine on a real host. The case moves the clock of the scheduler forward.
- NOT RUN: a volume that no longer answers. The limit was proven with a look and a search that sleep.
