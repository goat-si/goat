# 2026-12-13 Claude tool env scrub, crash orphan reaper, browser handoff tab (#5684, #5694, #5708)

Lane: security and process-lifecycle bundle on `goat2` (base `12a55f7e54`). Class **C4** (secrets in agent
shells, process signalling after a crash, a new hidden host worker mode). `crates/goat2-host-core/src` stays untouched.

## Root causes, verified on `12a55f7e54`

### #5684: Anthropic credentials in every Claude Bash command

- `crates/goat2-engine-claude/src/launch/build.rs` `build_launch` removes GOAT host identity and Claude session
  variables from what the CLI inherits, but the CLI needs `ANTHROPIC_API_KEY` (or `ANTHROPIC_AUTH_TOKEN`,
  `CLAUDE_CODE_OAUTH_TOKEN`) for its own API calls, and Claude Code hands its whole environment to every Bash
  command, hook and stdio MCP server it starts. Runtime mode does not matter: nothing on the Claude path scrubs.
- Reproduced with the real Claude Code 2.1.346 CLI against a local mock of the Messages API (scratch probe; the
  mock answers the first turn with one Bash `tool_use` that writes variable NAMES to a file): the Bash command sees
  `ANTHROPIC_API_KEY`.
- `CLAUDE_CODE_MESSAGING_TOKEN` / `_SOCKET` are exported by Claude Code itself to its own Bash commands (documented:
  "Set by Claude Code, not by you"), per session, for a local Unix socket; GOAT already removes inherited copies
  (`REMOVED_ENV`). Left as Claude Code's contract (decision below).
- Rejected: `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1`. Measured on 2.1.346 it **forces the permission mode to default**
  ("Permission mode forced to default -- CLAUDE_CODE_SUBPROCESS_ENV_SCRUB is set") and the Bash call was denied,
  which breaks GOAT's full-access default; it also strips `NPM_TOKEN`, password URLs and `CLAUDE_CONFIG_DIR` and
  puts Linux Bash in a PID namespace.
- Rejected: an inline `CLAUDE_CODE_SHELL_PREFIX=/usr/bin/env -u ... /bin/sh -c`: Claude quotes the prefix as one
  executable path (exit 127, measured).

### #5694: Bash command groups outlive a SIGKILLed host

- The host already kills recorded engine process groups (the CLI's own group) after a crash
  (`crates/goat2-host/src/server.rs` `kill_leftovers`, identity-checked). Claude Code starts each Bash command
  as the leader of a **new** process group (measured: wrapper pid == its pgid, `ping` in that group, CLI in
  another), so those groups are not covered.
- The live sweep for jobs that leave the CLI group (`process/unix.rs` `sweep_detached_marked`) matches the
  `GOAT2_CLAUDE_CLI_MARKER` env entry. On macOS `ps axeww` does not show the environment of SIP-protected
  binaries: measured for `/bin/sleep` and `/sbin/ping` (hidden) against `python3` (visible). The issue's orphans
  are exactly `/bin/zsh|bash` + `/sbin/ping`, so even a graceful stop misses them on macOS, and nothing at all
  runs after a SIGKILL.
- Windows: `ProcessTree` puts the CLI in a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
  (`crates/goat2-engine-api/src/windows_job.rs`): the kernel ends the tree when the host dies. Unchanged.

### #5708: finished-run cleanup closes the page the agent handed over

- `apps/web/src/browser/Goat2BrowserHost.tsx` `closeFinishedAgentBrowserTabs` closes every unprotected, known-idle,
  hidden agent tab when the run goes running -> idle. An agent that opens a page "for you to test" and stops
  leaves exactly such a tab, so the right panel loses it. Idle agent tabs hibernate since PERF-P0-04
  (`docs/design/devlog/2026-12-10-perf-p0-04-iosurface-agent-tab-hibernation.md`), so a kept tab costs no live guest.

## Decisions (round 2, after the A-gate)

A-gate round 1 (gpt-6.1-terra xhigh) returned REVISE with three P1s: start time against file mtime is no identity
proof; registration and recovery races; the claimed credential boundary was wider than measured. Each is folded
below with new measurements (real Claude Code 2.1.346 CLI, scratch mock API, bash and zsh):

- A prefix set in the process environment is **overridden by a repository's `.claude/settings.json` `env`** (a
  probe prefix there ran, and the key leaked); the same prefix in the launch's `--settings` `env` (Claude's
  command-line tier, above project, local and user settings) held. So the prefix goes in `--settings`.
- Claude passes `$1` as a script for the shell it chose (it sources `shell-snapshots/snapshot-<bash|zsh>-*.sh`,
  then `shopt`/`setopt`), so the wrapper must run it with that shell; `/bin/sh` would be dash on Linux.
- `ps` shows the **arguments** of SIP-protected `/bin/sh` and `/bin/bash` on macOS, only their environment is
  hidden. A first comment line `# GOAT2_CLAUDE_CLI_MARKER=<uuid>` in the `-c` script therefore names the command's
  shell exactly. `ps` prints an argument's newline as a line break, so the sweep must not parse `ps` text (a
  value with a newline could forge a row); it reads each process's own argv and environment instead.
- Through the wrapper: the Bash command, a `PreToolUse` hook and a stdio MCP server all lose `ANTHROPIC_API_KEY`
  and `CLAUDE_CODE_MESSAGING_TOKEN` and keep `NPM_TOKEN`, `DATABASE_URL`, `CLAUDE_CODE_MESSAGING_SOCKET`, the
  marker and a canary, in bash and zsh; exit status 7 comes back as "Exit code 7"; a shell function from the
  person's rc (via Claude's snapshot) still works; the shell leads its own process group.

1. **#5684: an engine's tool commands never see the credentials that engine signs in with.** GOAT writes
   one prefix per launch record, `<data dir>/claude-processes/live/<marker>/shell-prefix.sh` (0700, deleted with the
   record), and puts `CLAUDE_CODE_SHELL_PREFIX=<it>` and the launch's marker in the `env` of the launch's `--settings`
   (normal and strict launches, macOS and Linux).
   The wrapper unsets `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_AWS_API_KEY`,
   `ANTHROPIC_FOUNDRY_API_KEY`, `ANTHROPIC_FOUNDRY_AUTH_TOKEN`, `AWS_BEARER_TOKEN_BEDROCK`, `CLAUDE_CODE_OAUTH_TOKEN`,
   `CLAUDE_CODE_OAUTH_REFRESH_TOKEN`, `CLAUDE_CODE_CLIENT_KEY_PASSPHRASE` (Claude Code env reference, every
   Claude-specific credential) and `CLAUDE_CODE_MESSAGING_TOKEN` (Claude checks a poster on macOS and Linux by
   process evidence; the token covers a poster that already exited and native Windows, per Claude's messaging docs),
   then runs a Bash tool script (it sources Claude's shell snapshot or tracks the working folder after it) with the
   shell Claude chose (snapshot kind, else `CLAUDE_CODE_SHELL`/`SHELL` when bash or zsh, else zsh or bash on `PATH`) and
   a hook or stdio MCP command line with `/bin/sh`, as Claude runs those without a prefix with the marker comment line first. A person's own
   prefix (launch-argument `--settings` env, else instance env, else inherited env) is chained through
   `GOAT2_CLAUDE_SHELL_PREFIX_NEXT` and gets the same scrubbed, marked script. Same in every runtime mode.
   Stated limits: general cloud identities Claude can also use (`AWS_ACCESS_KEY_ID`/`AWS_SECRET_ACCESS_KEY`/
   `AWS_SESSION_TOKEN`, `GOOGLE_APPLICATION_CREDENTIALS`) are the person's own tooling identity too and stay; an MCP
   server whose own config sets one of the removed names loses it; managed settings can replace the prefix; the
   status line is not run in stream-json mode (untested); a same-user process can still read the CLI's own
   environment and the OAuth file in the Claude home (the OS sandbox is that boundary); Windows unchanged. Codex and
   ACP terminals are separate engine contracts and stay out of this change.
2. **#5694: exact identity, crash registry, immediate reaper, startup sweep.**
   - Identity: a process belongs to a launch only when its own environment has the entry
     `GOAT2_CLAUDE_CLI_MARKER=<uuid>` or one of its arguments starts with the wrapper's line
     `# GOAT2_CLAUDE_CLI_MARKER=<uuid>\n`, read from the kernel per process (macOS `KERN_PROCARGS2`, Linux
     `/proc/<pid>/environ` and `cmdline`), same uid, never pid <= 1, self or parent. No `ps` text, no clocks.
   - Signals: a group is signalled only when its leader (pid == pgid) is itself a match; otherwise only the
     process. Never the sweeper's own group or the host's group (the reaper gets it as an argument). Before KILL the
     scan runs again and only still-matching processes are killed (no signal to a pid reused during the TERM grace).
   - Registry: `<root>/live/<marker>` holds the owner id (one per host process) and is written before the CLI is
     spawned. A sweep repeats scans (every 250 ms, until 1 s passes with no match, at most 5 s), so a command whose
     wrapper had not yet started its shell when the CLI died is still found, and removes the file only when the last
     scan found nothing. The live end-of-process sweep uses the same scan (it now also finds SIP shells) and removes
     the file the same way.
   - Crash paths, serialized by an exclusive lock on `<root>/sweep.lock`: (a) the reaper
     (`goat2-host --claude-orphan-reaper <root> <owner> <host pgid>`), started once per host on the first registration
     through the spawn guard, stdin a pipe whose write end only the host holds (close-on-exec), stdout and stderr
     null, host runtime env scrubbed, cwd `/`, own process group, closes inherited descriptors >= 3 first; on EOF it
     sweeps its owner's files and exits. Spawn failure is logged; the startup sweep still covers. Enabled only from
     `main`, never in tests; an integration test runs the real binary in reaper mode. (b) `claude_factory` at host
     start (after `store.lock`) snapshots other owners' files and sweeps them on a background thread.
   - Stated limit: on macOS a SIP binary left in a group whose leader already exited (`ping &`, then the shell
     ends) has no readable marker; non-SIP processes still carry the environment marker. Windows keeps the Job Object.
3. **#5708: explicit handoff of the run's last agent tab.** On running -> idle or failed, the thread's most recently
   opened or woken agent tab that the cleanup would close is handed to the person instead: it leaves agent ownership
   (no agent cleanup closes it again), stays a selectable right-panel Browser tab, and then lives like any tab the
   person opened (idle hibernation drops its guest, the person closes it). Other unprotected agent tabs close as
   today; protected tabs and the archive path are unchanged; panel visibility and selection do not change.

## A-gate round 2 and what was built

A-gate round 2 (same reviewer, continued) kept two P1s, both folded into the build:

- *A fresh scan still races pid/pgid reuse.* Each signal is now bound to the process the scan found, checked right
  before it: macOS compares the per-boot unique id (`proc_pidinfo` `PROC_PIDUNIQIDENTIFIERINFO`, never reused in a
  boot); Linux opens a pidfd first, then compares the start time, and signals through `pidfd_send_signal` (kernels
  without pidfd fall back to the start-time check). A group is signalled only through its own leader, re-checked the
  same way, so the group id cannot have been handed on (a pgid stays reserved while its leader lives); a non-leader
  is signalled alone; the sweeper's own group and the host's group are never signalled
  (`crates/goat2-engine-claude/src/process/scan.rs`).
- *A paused wrapper can start after the sweep.* The record is never deleted while one of its processes is found, and
  deleting it removes the shell prefix file itself, so a wrapper that resumes after the sweep cannot start: Claude's
  `bash -c "'<prefix>' ..."` fails to exec a missing file (test `a_forgotten_record_starts_no_more_commands`). The
  pending stage is visible to the scan anyway: Claude's `bash -c` names the record folder in its argv.

Built (commits on branch `goat/7f43e778`):

- `crates/goat2-engine-claude/src/process/orphans.rs`: `ProcessRegistry` (records, owner id per host process, the
  shell prefix, crash sweeps under `sweep.lock`), `LaunchRecord` (end-of-CLI sweep and Drop kill, both through the
  scan), the reaper (`enable_reaper`, `maybe_run_reaper_from_args`, `run_reaper`).
- `crates/goat2-engine-claude/src/process/scan.rs`: kernel reads (`KERN_PROCARGS2`, `/proc`), the exact matcher, the
  identity-bound signal. It replaces the `ps axeww` text parser in `process/unix.rs`.
- `crates/goat2-engine-claude/src/launch/tool_env.rs`: `route_tool_commands` (prefix in the launch's `--settings`
  env, a person's prefix chained, another GOAT prefix not chained).
- `crates/goat2-engine-claude/src/engine/inner_process.rs`: the record is made before the spawn and removed again if
  the CLI does not start (`RecordGuard`).
- `crates/goat2-host-engines/src/engine/claude.rs`: `record_launches` from `claude_engine` (host start, after the
  store lock); `crates/goat2-host/src/main.rs`: the reaper mode and `enable_reaper` for a serving host.
- `apps/web/src/browser/Goat2BrowserHost.tsx`: the handoff of the run's last agent tab.

## Verification (fresh, macOS arm64, head of this branch)

- RED on the old code (production files reverted, the new tests kept):
  `cargo test -p goat2-host-engines --test claude_host_crash`:
  `a_command_claude_starts_never_sees_claudes_api_key ... FAILED` ("#5684: Claude's API key reached the command it
  started") and `the_next_host_ends_the_claude_command_a_sigkilled_host_left_running ... FAILED` ("#5694: Claude's
  command outlived its SIGKILLed host and the next host's start"). `vitest run
  src/browser/Goat2BrowserHost.agentTabs.test.tsx`: 3 failed (the three handoff cases), 7 passed (the archive control
  among them).
- GREEN: `cargo test -p goat2-host-engines --test claude_host_crash --test claude_host_crash_reaper` 6 passed (the
  stand-in CLI starts `/sbin/ping` the way Claude starts a Bash command; the host is SIGKILLed; the next host's
  `claude_engine`, and separately the reaper alone, end ping, its shell and the CLI; an unrelated process survives; the
  record is gone). `cargo test -p goat2-engine-claude` all pass (lib 150). `vitest` agentTabs + host 15 passed.
- Real Claude Code 2.1.346 (scratch, local mock Messages API, no account), the prefix GOAT writes, put in `--settings`,
  a hostile project `.claude/settings.json` prefix present: Bash command, `PreToolUse` hook and stdio MCP server all
  without `ANTHROPIC_API_KEY` and `CLAUDE_CODE_MESSAGING_TOKEN`, with `NPM_TOKEN`, `DATABASE_URL`, the messaging socket
  and the marker kept; the project prefix never ran; the marker line visible in `ps` args of SIP `/bin/bash` and
  `/bin/zsh`; rc functions and exit status preserved. Baseline without the prefix: both names present.
- `cargo clippy -p goat2-engine-claude -p goat2-host-engines --all-targets -- -D warnings` clean; `cargo fmt --all --check`
  clean; `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm check:frontend --changed origin/goat2` pass.
- Pre-existing, not this change: `goat2-host-engines` `engine::acp::tests::factories::listed_session_pages_stay_with_their_instance_and_launch`
  fails on this Mac on `origin/goat2` sources too ("Incoming transport closed" from its Python mock agent);
  `cargo clippy -p goat2-host --bin goat2-host -- -D warnings` stops on an unused import in the untouched
  `crates/goat2-host/src/mcp.rs`.
- NOT RUN: Linux and Windows builds (no cross targets on this Mac; the PR's Fast Rust check compiles the Linux paths);
  a real signed-in Claude turn (the mock covers the CLI's own handling); a packaged-app run.

## C-gate (dual review) and what changed after it

Both reviewers ran on `dc12d0820d`: `xai/grok-4.7` xhigh APPROVE, `anthropic/claude-opus-5-5` xhigh APPROVE, no P0/P1.
Their P2s and the cheap P3s were fixed on the same branch before the PR:

- Matching is anchored (both): an argument counts only when it starts with `# GOAT2_CLAUDE_CLI_MARKER=<uuid>\n`, is the
  record's `shell-prefix.sh`, or starts with that path as a whole word (bare, `'...'` or `"..."`); the environment
  entry stays exact. A `grep`, `tail` or editor that merely names the launch is no match (test
  `look_alikes_of_a_launch_do_not_match`).
- Records are removed only after two complete passes 250 ms apart find nothing (grok). A pass is incomplete when the
  pid list may be cut short or a live, non-zombie process of this user cannot be read; then every record stays.
  Other Unix systems (no reader) never install a registry and never remove one.
- Hooks and stdio MCP command lines run in `/bin/sh`, only Bash tool scripts in the person's bash or zsh (opus): a
  printing `.zshenv` or zsh globbing can no longer change a hook's output or status (test
  `the_prefix_runs_the_script_with_the_shell_claude_chose`, real CLI re-run).
- A handed-over tab also leaves `useAgentBrowserSessions` through a new `release` (both), without being recorded as
  closed (web test).
- The prefix exits 127 if an `exec` fails (grok); `enable_reaper_command` is set-once (opus); the launch's marker is
  pinned in `--settings` too (opus); the reaper closes descriptors from `/dev/fd` or `/proc/self/fd` with no cap
  (grok); the start error no longer names the data dir (opus); the crash harness kills only on a failing test,
  through the production identity-checked sweep, and its host child is killed on drop (opus); a live `scan` test
  finds exactly the marked children (grok).

Kept as is, deliberately: the handoff picks the agent's most recently opened or woken tab among all of the thread's
agent tabs. When that one is busy or visible it stays agent-owned and older idle tabs close as before, which retains
the fewest pages. One handed-over tab per finished run can accumulate; it hibernates when idle and the person closes it.

Stated limits (in addition to decision 1): `record_launches` fails open (logged) when the records folder cannot be
made, so Claude still starts; a spawn site outside `spawn_guard` could inherit the reaper's pipe and delay its sweep
until that process exits (the next host start still sweeps); the interactive Claude terminal (`terminal_resume_args`)
does not use the prefix yet; a wrapper may pick another bash than Claude when `CLAUDE_CODE_SHELL` names none and
`PATH` holds two.

Fresh receipts after the fold (macOS arm64): `cargo test -p goat2-engine-claude` all suites pass (lib 151);
`cargo test -p goat2-host-engines --test claude_host_crash --test claude_host_crash_reaper` 6 passed;
`cargo clippy -p goat2-engine-claude -p goat2-host-engines --all-targets -- -D warnings` clean; `cargo fmt --all --check`
clean; `vitest` agentTabs + host 17 passed; real Claude 2.1.346 probe as above under bash and zsh.
