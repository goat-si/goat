# Codex, Claude and Antigravity cloud drivers (Cloud-PR-3 of 5)

## Goal

Replace three of the five refusing cloud drivers with working ones, on official surfaces only: the installed `codex` and `claude`
programs, and the Gemini Interactions API with a stored API key. Work class C4 (credentials, outbound requests, child processes, cost).
Branch `feat/cloud-agents-pr3-codex-claude-antigravity` into `goat2`, on top of #7212 (`1fbf6b871e`).

## Observed behaviour (macOS, 2026-12-24)

| Provider | What was run or read | Result |
|---|---|---|
| Codex 0.179.0 | `codex exec --cloud --json -m gpt-6-luna` | `thread.started` with a UUID, then items and `turn.completed`, 36 s for a one-word task |
| Codex | the same with an effort, or with `--sandbox` | refused before a start |
| Codex | timing | `thread.started` after 3 to 4 s, `turn.started` after 5 to 6 s |
| Codex | SIGINT to the program while a turn ran a command, and right at `turn.started` | it ended in 2 to 3 s with exit code 1 and no further event, and a resumed turn answered that the earlier one was interrupted |
| Codex | the program started with SIGINT ignored, as from a background job of a shell, then SIGINT | it ended after 1.2 s, so a stop works there too |
| Codex | SIGKILL to the program while a turn ran, then a resume at once | the cloud turn went on, and the resume was refused: "remote thread already has an active turn" |
| Codex | `codex exec resume --cloud --json <id>` | the same thread continued. `--model` is refused there |
| Codex | a Git folder with only a public GitHub `origin` | that repository was cloned, at its default branch, also when the folder had another branch with its real commit |
| Codex | writing a file in that session, which had no `--env` | "Read-only file system" |
| Codex | `--env` with an unknown id | "thread/start failed: gRPC failed; request outcome may be unknown" |
| Claude 2.1.353 | `claude --cloud <task>` without a terminal | refused: it "requires an interactive terminal" |
| Claude | the same in a pseudo-terminal that is not the controlling one | the terminal check passes. A new configuration shows its first-run setup. After that every new folder is asked about ("Trust this folder?"), also below a trusted parent. After the answer, signed out, it prints that a claude.ai sign-in is needed |
| Claude | `claude -p <text> --cloud <id> --output-format json`, signed out | `{"ok":false,"session_id":...,"error":...}` |
| Claude docs | code.claude.com, "Use Claude Code in the cloud" | one repository, cloned from the folder's GitHub remote. When a branch is not on GitHub the session starts elsewhere. A follow-up is queued and the program exits. No status or stop command |
| Gemini docs | ai.google.dev, Antigravity agent, environments, background execution | `POST /v1beta/interactions` with `agent`, `environment`, `background` and `agent_config.model` answers with an id at once. `GET` and `/cancel` by id. `x-goog-api-key`. No branch field for a repository |
| agy 1.6.2 | `agy --remote-agent --print` | refused: "--remote-agent does not support --print yet" |
| Git | anonymous `git ls-remote` without any Git configuration | the branch line for a public repository, nothing for a missing branch, "could not read Username" for a private or missing repository |

## Decisions

1. **Codex runs `codex exec --cloud --json`, prompt on stdin, values as `--name=value`.** A detached task owns the program from its spawn, follows it to its end and keeps the
   latest state in memory. The start returns at `thread.started`. If the caller is gone by then, the task interrupts the turn, so no paid turn runs unseen.
2. **A stop is SIGINT to the program itself** (a wrapper forwards it, so the group would get it twice), at `turn.started` or later. It counts as stopped only when the program was still running, then exits by itself, and reported no error in its events or on its error output. A program that lost its connection exits with the same code, so its outcome is unknown. While it does not end, the
   answer is an unknown outcome, the program is followed on and the stop can be sent again. A stop never kills. A program that a signal ended says nothing about its turn, so the session is `not_reported`. The group is on
   record with `owned_groups`. A stop while a message still starts is sent to that message's program and takes effect once its turn began. Without SIGINT nobody could stop a turn, so Codex is not offered on Windows. A turn also ends with its program when a helper holds the output open. A stop answers without an error only when the last turn GOAT followed is over, so after a restart it is refused.
3. **One turn per session.** A session is reserved before a resume, so of two messages at once one is refused. After GOAT restarted, Codex itself refuses a message to a running turn. After that refusal, and after a message whose program ended without a clear answer, the turn before it no longer speaks for the session: a read is `not_reported` and a stop is refused or unknown. The message without a clear answer returns `not_reported` with an explanation, because the dispatcher stores nothing with an error.
   Since #7233 the dispatcher also runs the steps of a session one after the other. Each driver asks right before it sends anything that costs whether a person asked for a stop meanwhile, and then sends nothing. The reservation
   stays, because it also covers a program that outlives its request.
4. **A finished or interrupted turn is `sleeping`**, so the dispatcher sends a message only with `allowWake`. Codex offers no steering.
5. **A session GOAT cannot read is `not_reported`**, a value of the open state list. It maps to idle, has no run and can make room in the list, which is an exception to foundation decision 16. It comes with a message
   that names the provider's page. This is what Claude starts and messages answer, and what a Codex session answers when GOAT no longer follows it.
6. **What Codex cannot do is refused or said.** An effort and a branch other than the default one are refused. `vmPreset` is the id of a saved Codex environment (`--env`). Without
   one the session can read the repository and not change files. The list of machines names that choice (`read-only`) before a start, and the session's message repeats it.
   Codex and Claude take exactly one repository.
7. **Claude starts in a pseudo-terminal with `--cloud=<task>`.** The output is read until the session's address appears, then the program is ended. It counts as refused only on known messages that mean nothing started and that the task
   does not contain. An address whose id the task contains does not count. Anything else, silence and an early exit are an unknown outcome. `--forward-home-settings=false` keeps this machine's Claude settings here. A task that is
   itself a session id or address, or longer than 100 KiB, is refused, because the option would attach to a session or the system would refuse the argument.
8. **One question of the program is answered: whether to trust the folder**, and only for the folder GOAT made for this purpose, which holds an empty repository and nothing
   that can run. It is one fixed folder per Claude home, below `~/.cache/goat2/cloud-start`, private to the user, made anew for every start and never through a link. A file lock lets one start use it at a time, across GOAT apps too, and a start that has to wait
   longer than 2 s is refused as busy. An account's list of trusted folders grows by one. The first-run setup is never answered. It is refused with the advice to open `claude` once.
9. **Claude has no official way to read or stop a session.** A read answers `not_reported` and starts nothing, a stop is refused with the page, and a message goes over stdin, is refused only for the program's own whole sentences that mean nothing was sent, is an unknown outcome otherwise, and always needs `allowWake`, because GOAT cannot see whether the machine sleeps. No steering is offered then. No spending limit is offered. A branch other than the default one is refused, because the start in an
   empty repository cannot prove it.
10. **Both programs run with the account's own home and nothing inherited from a GOAT or agent session.** Codex uses its `home_layout`, materialized as for a thread. Claude uses `instance_launch`.
    Provider keys of the environment, Claude's session variables and `CCR_FORCE_BUNDLE` are removed.
11. **Antigravity uses the Gemini API with the stored key only**, in the background and by polling. `previous_interaction_id` and the environment id continue a session, and `/cancel`
    stops it. After a message without a clear answer the session is `not_reported` and takes no further message or stop. The API does not name the lost interaction, so reading cannot clear this. The mark is stored with the session and outlives a restart, and the person is told to start a new session. A stop and a message of one session never run at the same time. A 404 is `not_reported` too, because a changed key answers the same. The Google sign-in is never read.
12. **Antigravity takes public repositories only.** A private one would need this machine's GitHub token as a header for all of github.com, which would let code in the sandbox act on everything that
    sign-in reaches. Decided with the requester. A branch other than the default one is refused too.
13. **The `agy --remote-agent` path is left out**, decided with the requester. It has no print mode and names no session.
14. **Repository answers state only what is proven.** The check is an anonymous `git ls-remote --symref` over https, without any configuration, prompt, helper or redirect. A public repository on its default branch is `accessible` with `public_repo` for Codex, which was seen to clone one. For Claude and Antigravity it is `unknown_unverified` and public until a live start was seen. A missing branch is
    `branch_not_on_remote`. Another existing branch is `unknown_unverified`. A repository that needs a sign-in is `unknown_unverified` for all three, with the Claude app's page for Claude. `gh api` on this machine then tells its visibility and default branch, if it can.
15. **Host policy is checked in each driver before every step that can cost money.** The account has to be in the list of allowed accounts. That list also leaves out accounts that are turned
    off, so those are refused too, which narrows foundation decision 21: such a session can be read and stopped, and not messaged. The dispatcher has a shared check too since #7233. Either one alone refuses.
16. **A key account's health does not depend on the Google sign-in.** For a provider that takes only a key, the sign-in state, a missing or failing program, reported usage and a shared sign-in close nothing. In the
    `gemini-api-key` mode the program uses the same key, so a lasting verdict (refused key, closed account, unpaid bill) still counts, and a passing limit does not. In `agent-platform` mode the stored key is a Google Cloud key and is no credential here. A pause is read from the settings before the verdict, so a paused account with an unpaid bill cannot be named either. Turning off, host policy and the sign-in generation work as before.
17. **Program output never leaves as it is.** Known errors become fixed sentences, and anything else becomes a general one, so no path or address of a person is answered.
18. **Shared code of the three drivers lives below `drivers/codex/`**, because the shared driver module belongs to the foundation. One shared test changes, agreed with the requester: it called `spawn` on every real driver, which would start paid sessions from `cargo test`.

## Plan audit

Independent, `claude-opus-5-6`, before any product code. Round 1: FAIL, no P0, nine P1, twelve P2. Eight P1 accepted. Declined: turning Claude off until a signed-in start was seen, because the brief allows that check to be
marked NOT RUN. Round 2: NEAR-PASS, no P0, two P1 (Claude output that comes from the task, a kill reported as a stop), both accepted. One P2 is solved in another way: a Codex start without a saved environment is
labelled as read-only and not refused.

## Code review

Independent, `claude-opus-5-6`, on `c7b4abc58c`: no P0, five P1, nine P2. All five P1 are fixed, each with a test that failed on the reviewed code.

| P1 | Fix |
|---|---|
| A stop during a message's start reported success while the new turn ran | decisions 2 and 11 |
| Reading the previous interaction cleared the mark of a lost message | decision 11 |
| A Codex program that failed after an interrupt counted as stopped | decision 2 |
| An unknown Claude follow-up failure was told as not sent | decision 9 |
| A paused key account with an unpaid bill could be named | decision 16 |

Round 2 on `f5719a2879`: no P0, one P1, five P2. The P1: after a Codex message with an unknown outcome, or one refused because another turn runs, the finished turn before it made a stop
report success (decision 3). It is fixed with a test that fails without the fix. The P2 are fixed too, the order of the table without a test of its own: error output that was cut off no longer counts as clean, Claude's reasons are matched as whole sentences, a stop
on a lost turn is an error in every case, a new session is in the table before its id is known, and the gap about lost Antigravity messages is described in full below.

A narrow check of that fix on `bf89f19203`: PASS, no P0 or P1. Its three P2 are wording and are fixed.

## Files

| File | Holds |
|---|---|
| `drivers/codex.rs` | the driver, arguments, event reading |
| `drivers/codex/follow.rs` | the task that owns a program, reservations, the interrupt |
| `drivers/codex/cli.rs` | program environment, empty repository, bounded run (also used by Claude) |
| `drivers/codex/access.rs` | policy check and repository check (used by all three) |
| `drivers/claude.rs`, `drivers/claude/start.rs`, `drivers/claude/terminal.rs` | the driver, the start and its screen, and the pseudo-terminal |
| `drivers/antigravity.rs` | the driver, requests and answers |
| `goat2-host-engines/src/providers/cloud_accounts.rs` | decision 16 |
| `cloud/dispatch_tests.rs` | the shared test of decision 18, agreed with the requester |

## Tests (each fails without its change)

1. A key account is chosen and may be named while Google is signed out, at its limit, or its program is missing. A paused, turned off or forbidden one, a refused key and a Google Cloud key are not. The sign-in generation stays.
2. On a forbidden account each driver refuses start and message and starts no program and sends no request. Reading and stopping work.
3. A read starts no program for Codex and Claude, and sends only `GET` for Antigravity. A message without `allowWake` is refused.
4. Codex, with a fake program that shows it started: arguments, stdin, every home combination, start at `thread.started`, end states, interrupt, refusal, unknown outcome, a caller that leaves before the id, two messages at once.
5. Claude, with a fake program that requires a terminal: address found through terminal codes, trust question, first-run setup, sign-in error, silence, JSON follow-up, a task that is an id, an address, an option or too long.
6. Antigravity, against a local server behind a seam for the request only: header, bodies, every status, an expired interaction, cancel, continuation, no Google sign-in.
7. A credential or a path that a program or an answer repeats reaches no answer.
8. `GEMINI_HOME`, `CODEX_HOME` and `CLAUDE_CONFIG_DIR` stay refused as settings.
9. The repository check ignores a Git configuration that rewrites addresses or names a helper.

The fake programs get a generous limit wherever a test does not check a limit, because a new script can take many seconds to start on a busy machine: two tests failed that way once with the product's 6 s. After that the driver tests
passed 48 of 48 runs, four at a time with `RUST_TEST_THREADS=4`. They fail when the test program itself is started with SIGINT ignored, because a shell script cannot undo that.

## Live checks of the finished drivers (macOS, 2026-12-24)

| Driver | Steps | Result |
|---|---|---|
| Codex 0.179.0, `gpt-6-luna`, a public repository | repository check, start, read to the end, message, stop | start answered after 5.0 s, the end and its text were read, the message ran, the stop was confirmed after 3.1 s |
| Codex, after the review fixes | start, read to the end, message, stop, and a stop 2 s after a second message | the stop was confirmed after 1.1 s, and the stop during the message's start ended that message's turn. Repeated after round 2 with the same result |
| Claude 2.1.353, own signed-out configuration | start through the trust question, message | both refused with "not signed in", the start after 1.7 s |

The first Claude run ended as an unknown outcome: the program drops keys while it draws. The driver now waits until the screen is quiet, and the fake program of the tests drops early keys too.

## Open Gaps

- NOT RUN: a signed-in Claude start and follow-up. Claude is signed out on the machine used. The terminal path was followed up to the sign-in error.
- NOT RUN: a live Gemini interaction. No stored key was found.
- NOT RUN: Codex with a saved environment, and whether it may then change files.
- Unproven: that `--model` and `--effort` reach a Claude cloud session. The program documents them for "the current session".
- Codex threads have UUIDs, which the shared page format (`task_...`) does not match, so a session links to the list of Codex tasks.
- A lost Antigravity message is stored with its session when the driver answers. When its caller left before that, the mark is in memory until the next read, so it is gone if GOAT ends first.
- That Codex refused a message because another turn runs is known in memory only. If GOAT ends before the next read, a read shows the stored state again. A stop is refused either way.
- A Codex turn that runs when GOAT ends can no longer be followed or stopped from GOAT.
- A Claude task is visible in this machine's process list while the start runs, because the program takes it only as an argument.
