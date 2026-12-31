# Aside CLI on Windows: finding it, and true sign-in states

## Goal
GOAT finds and starts the Aside CLI on Windows, says "signed out" only when that is known, and never opens a closed Aside
by itself.

## Baseline & Audit Evidence
Baseline `eddded590c5`. Observed on Windows 11 on 2026-12-31 with Aside 2.0.2653.51 and its CLI 2.26.1229.110. "CLI source"
is the readable program text inside the signed CLI.

- The official installer (`https://releases.aside.com/install.ps1`) puts a native `aside.exe` in
  `%LOCALAPPDATA%\Aside\CLI\current` and adds it to the user PATH. GOAT did not know that folder.
- The check and the bridge looked for the CLI in different ways.
- `aside usage` prints "Sign in first: run 'aside login' (or start Aside Browser)." when it cannot use the local service of
  Aside and nobody ran `aside login`. The text of a real sign-out is "Account u0 is signed out. Sign in to it in Aside
  Browser." (CLI source). GOAT took the first for a sign-out and did not know the second.
- Without `--account`, `usage` prefers the account of `aside login`. A local turn uses the account of the app (CLI source).
- A start failure, a timeout, an old CLI and an unknown answer were all shown as signed out. The shared mapping turned an
  unknown sign-in with a warning into `logged_out`, a closed Aside included.
- Reported on 2026-12-31 from a second Windows machine: CLI 1.26.906.1630 beside a current app. `aside usage --json` ends with
  "error: unknown option '--json'".

### Commands GOAT runs by itself
From the CLI source, the same on macOS and Windows. Linux has no Aside app, so nothing can open there.

| Command | When | Opens a closed Aside | Now |
| --- | --- | --- | --- |
| `--version`, `usage --help` | check, settings page | no | once per CLI file and process |
| `usage --json` | check | no | after the version, for a local turn only while Aside runs |
| `account list --json` | settings page, check | yes | only while Aside runs |
| `host list --json`, `host profiles --json` | settings page | yes | only while Aside runs |
| `skills list --json` | every new or resumed session, so every check | yes | only while Aside runs, else after the first turn |
| `session stop` | start of the bridge, for runs a crash left behind | yes, for a remote host only without `aside login` | only while Aside runs, or for a remote host after `aside login`, else the journal keeps them |

`exec`, `session resume`, `steer`, `queue` and `delete` follow an action of a person and are unchanged.

## Decisions
- `goat2_engine_api::aside_cli` finds and starts the CLI for the check and the bridge, from the given environment only. On
  Windows: a native program on PATH, an npm shim on PATH, the official folder. No script goes through `cmd.exe`.
- "Is Aside running" is `GET http://127.0.0.1:21420/health`, which the CLI asks too. No proxy, no redirect, 3 s (Windows needs 2 s
  to report a closed port). Only an answer with
  `service: "aside-daemon"` and `ready: true` counts, and it proves nothing about the sign-in.
- A CLI is new enough when `aside usage --help` begins with "Usage: aside usage". 2.26.1228.557 and 2.26.1229.110 do.
  1.26.906.1630, 2.26.1209.2245, 2.26.1220.1820 and 2.26.1222.1922 print the general help, and none starts a task. Every tested
  CLI with `usage` has the other commands too. A CLI without `usage` that takes `--json` at the top level could read
  `aside usage --json` as a task (inferred from its help), so an older one gets no other question.
- The version is not compared. The changelog names the suite, not the build: a CLI 2.26.1224.1830 has `usage` (reported on
  2026-12-31 from a Mac), although the entry is 2.26.1224.1901.
- Which account: `currentAccountId` of `account list --json` follows the default saved by `aside account use`, else the app's current
  account. `exec` chooses in the same order, and its `--agent` changes only the browser profile (CLI source). When the saved
  account is gone, `account list` fails and the sign-in stays unknown.
- The closed and unknown states of this check do not block a turn. Neither does a signed-out account of a local turn: `exec` then
  prints a warning and refuses only Aside's own models, with or without `aside login` (CLI source, 2.26.1229.110). GOAT reads
  no credentials, so it cannot tell that a person has no connected provider. The row says "signed out" and that connected
  providers still work. A refused token and a sign-out for a remote host still block.
- Work that names no account passes over a signed-out Aside account while another one is ready. `provider.list` and the thread move
  accept such an account, as child tasks do. They know it by the text of the check, one constant, because older hosts report
  a closed Aside with the same states. A closed Aside stays "not ready".
- Whether a run left behind can be stopped is asked for 8 s at most, then the run stays in the journal.
- Only `usage` waits for a CLI that is new enough. `skills list`, `account list` and `host list` are in the help of 1.26.906.1630
  already.
- Without a CLI the bridge starts nothing. A bare `aside` would let a relative PATH entry choose the program.
- The update message points to Settings > Developers in Aside. The changelog of 2.26.1206.513 says that the Windows CLI
  "updates to the latest version again", so `aside update` may fail in older ones.
- When the used account is signed out and another one is signed in, the message says so. GOAT never switches accounts.
- The status shows the version of the CLI instead of the bridge's own 0.1.0.

### Changes on macOS and Linux
- macOS follows the same states and the same rule for commands that open Aside. Someone who used `aside login` and closed Aside
  now reads "closed" where the check said ready, because a local turn does not use that sign-in.
- With Aside closed, the settings page also stops asking for hosts, even if `aside login` could answer.
- The check now looks in `~/.local/bin` first, as the bridge did.
- Linux: a failed check without a clear answer is unknown, no longer signed out.

## Verification
Throwaway host from this branch on Windows, own data folder and port, and a fake CLI that records every command.

| Case | Shown | Commands sent |
| --- | --- | --- |
| Baseline, Aside closed | signed out | `usage`, `skills list` (opens Aside) |
| Aside closed, check and settings page | closed, sign-in unknown | `--version`, `usage --help` |
| Host with the old PATH, baseline | signed out | none |
| Host with the old PATH | CLI found, closed | `--version`, `usage --help` |
| App there, CLI missing | CLI missing | none |
| CLI 1.26.906.1630, Aside open | too old, sign-in unknown | `--version`, `usage --help`, the lists, never `usage --json` |
| Used account signed out, no other | signed out, connected providers still work | list, usage |
| The same, turn on a connected provider | answered | `exec` |
| The same, turn on Aside's own model | the CLI's reason: sign in again | `exec` |
| Remote host, run left behind, Aside closed | stopped after `aside login`, else kept | `usage --json`, then `session stop` |
| `aside.exe` behind a relative PATH entry | not installed | none, not started |
| Used account signed out, other signed in | says exactly that | list, usage |
| Other account chosen in GOAT | ready, turn answered | `--account u1` in check and turn |
| npm shim | ready, turn answered, `& "quote" %PATH%` unchanged | the same |
| CLI cannot reach Aside, hangs, odd answer, cannot start | unknown with the reason | |
| Another program on the port | unknown | `--version`, `usage --help` |
| Aside starts during a turn | leftover run stopped, then skills listed | `exec` first |

Real CLI, Aside closed: "closed". No Aside process in 30 s of sampling, no change in its data folder.

`cargo test -p goat2-engine-api -p goat2-aside-acp` and clippy for both and `goat2-engine-acp`: pass on Windows.

- NOT RUN: real sign-in state, live models and a real turn. Nobody is signed in to Aside on the test machine.
- Reported on 2026-12-31 from a Mac with Aside open and signed in: the health answer has `service: "aside-daemon"`, `ready: true` and
  `status: "running"`, and `usage --json --account <current>` answers with the plan.
- NOT RUN: this branch against a real Aside that is open.
- NOT RUN: macOS by hand.

## Open
- The sign-in handoff of other providers and the Aside browser engine have their own lookup of the CLI and do not know the
  official Windows folder.
