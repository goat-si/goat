# Access modes across a live session, and the ACP gaps beside them

## Goal
A thread runs in the access mode it shows. A live engine process that fixed its mode at launch is replaced when the
thread's mode changes, and the conversation goes on. ACP agents report mode switching, provider retries and their child
sessions as they are.

## Baseline & Audit Evidence
Baseline `b647ab1ddfa6c9874a49f7ed94cda13d7e3e19c9`, 2026-12-27.

Observed (new tests on the unchanged sources):
- A thread switched from full access to approval-required ran its next turn on the full-access process. The same for
  entering and leaving Plan, and for a mode changed while the process was starting.
- The live row of a native subagent went out with a credential of its prompt unmasked.
- The child sessions of an ACP v2 agent without a tool adapter in GOAT were read but never shown.
- Mistral Vibe's provider retries were notices only.
- The stored row of a finished native subagent kept a credential of its prompt and its answer.
- After the engine had refused a changed mode, resuming a paused goal ran it on in the old one.
- `get_turn_item` answered "item not found" for an agent of a native workflow.

Already in the baseline, now covered by tests here: a native subagent that starts after its turn is shown on the run
that started it, `RuntimePolicy.extra_roots` holds the added folders apart from the read-only skill folders, and the
v2 `subagent_update` / `session_message` frames are read for every v2 agent.

Observed with the real Grok CLI (`@xai-official/grok` 1.0.116 and the alpha 1.0.121, Linux x64, an empty home):
- `--permission-mode acceptEdits agent stdio` exits 1 with "--permission-mode acceptEdits is only supported when the
  session runs on the daemon", also with `--leader`. `default`, `auto` and `--always-approve` answer `initialize`.
- 1.0.116 refuses `session/new` with `additionalDirectories`: "additionalDirectories is not supported: a session works
  only in its cwd".
- `--add-dir <folder>` before `agent stdio` starts normally, also for a folder that does not exist. With 1.0.116 no
  file of the session then named the folder.

## Decisions
- The session records the mode it was started in and whether that is Plan. It takes over a turn's mode only when the
  engine reports `supportsRuntimeModeSwitchInSession`, so an accepted turn never hides the mode of a process that kept
  its own.
- The restart follows the rule for changed MCP servers: not for a continuation, which is the rest of a turn the process
  runs, and not for a session that cannot resume.
- A mode changed during a start is checked again before the session is admitted.
- Resuming a goal sends the engine no settings, so the session is given a changed mode first. When it refuses, the
  goal stays paused and the person gets the reason.
- Claude reports no switch in its session, so it now gets a new process for every mode change, Plan included.
- Grok keeps the `default` launch for auto-accept-edits: Grok asks, and GOAT's policy answers for edits in the
  workspace. Grok stays out of the additional folders, since a chat would silently lack them. The coordinator confirmed
  both on 2026-12-27.
- Muse and OpenCode take additional folders: their drivers already pass them on.
- An ACP session switches modes when GOAT writes its modes and it offers a choice, one of which works and asks. With
  only a plan mode and one that never asks it could not go back from full access, so it gets a new process.
- A rate limit that Vibe waits out is a provider error. A usage limit would end the wait. Vibe numbers no attempts, so
  they are counted per turn.
- For an agent whose tool calls name no subagents, the first child-session frame with a task or a title opens the row.
- An id that is no item in any run of the thread is asked of the live session. An item of another run stays not found.
- fx offers no auto-accept-edits, and Pi and MHC no auto: they run those as another mode.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/providers-runtime-mode-respawn-and-acp-parity` | WAVE2-GROK-FX-ACP-RESPAWN | host core, host ports, host engines, ACP engine | see the pull request |

## Verification Proofs
Linux x64. On `c790f00af1` (this work with `goat2` at `2d0452f744` merged in):
- `cargo test -p goat2-host-core -- --skip timeout_kills_grandchild_process_group` -> 833 unit and 10 integration tests
  passed.
- `node scripts/check-ratchets.ts` -> exit 0, no baseline changed, host core at 87,986 of 88,000 lines.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.

On `f255fccbe1` (the same sources of the four crates before that merge):
- `cargo test -p goat2-engine-acp -p goat2-host-engines -p goat2-host-ports -p goat2-host-core` with the same skip ->
  passed, except `every_memory_turn_off_path_revokes_first`, which failed on the baseline sources too and which #7549
  fixed.
- `cargo clippy` for those crates with `--all-targets -- -D warnings` -> clean. `cargo fmt --check` -> clean.
- `cargo check -p goat2-host --all-targets` -> clean.

Independent review: two read-only rounds (Codex `gpt-6.1-terra`, xhigh). Round 1 had three P1: two were fixed, and the
Grok folder one fell away with the CLI findings above. Round 2, on `f398f81cdb`, had two P1 (the goal resume and the
stored subagent row above). Both are fixed in `f255fccbe1`, each with a test that failed before.

NOT RUN: a third review round of those two fixes. The `goat2-host` tests (the machine has no `libstdc++` to link them).
macOS and Windows. A mode change in a signed-in Grok chat.

## Open Gaps
- A registry agent that offers no mode that asks still acts in its own mode in approval-required, as in the baseline
  (`registry_mode_write` keeps it): GOAT answers only the requests the agent sends.
- A session that is not resumable keeps its process after a mode change, as for changed MCP servers. Grok 1.0.116
  reports `loadSession`, so its sessions resume.
- The web composer has its own table of modes per driver (`apps/web/src/composer/providerExecutionModes.ts`) and does not
  read the manifest's list.
- Grok's additional folders: check again when `agent stdio` accepts `additionalDirectories`.
