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
   `<data dir>/claude-processes/shell-prefix.sh` (0700, rewritten at each host start) and puts
   `CLAUDE_CODE_SHELL_PREFIX=<it>` in the `env` of the launch's `--settings` (normal and strict launches, Unix).
   The wrapper unsets `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_AWS_API_KEY`,
   `ANTHROPIC_FOUNDRY_API_KEY`, `ANTHROPIC_FOUNDRY_AUTH_TOKEN`, `AWS_BEARER_TOKEN_BEDROCK`, `CLAUDE_CODE_OAUTH_TOKEN`,
   `CLAUDE_CODE_OAUTH_REFRESH_TOKEN`, `CLAUDE_CODE_CLIENT_KEY_PASSPHRASE` (Claude Code env reference, every
   Claude-specific credential) and `CLAUDE_CODE_MESSAGING_TOKEN` (Claude checks a poster on macOS and Linux by
   process evidence; the token covers a poster that already exited and native Windows, per Claude's messaging docs),
   then runs the script with the shell Claude chose (snapshot kind in `$1`, else `CLAUDE_CODE_SHELL`/`SHELL` when
   bash or zsh, else zsh or bash on `PATH`, else `/bin/sh`) with the marker comment line first. A person's own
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

## Verification plan

- #5684: unit tests in `goat2-engine-claude`: the launch's `--settings` env carries the prefix (normal and strict)
  and chains a person's prefix by priority; the wrapper, run the way Claude runs it, drops every listed name, keeps
  others, picks the shell from the snapshot kind, adds the marker line, keeps the exit status, chains a prefix.
  Real-CLI RED->GREEN in scratch (baseline leaks; wrapper in `--settings` holds against a project prefix).
- #5694: unit tests for the exact matcher (env entry, argv line, look-alikes rejected) and the group rule; crash
  tests (unix): a host process (the test binary re-run in a child mode) starts a fake CLI through `ChildProcess`
  that starts a wrapped `/sbin/ping` (macOS; `sleep` on Linux) in a new session; the test SIGKILLs the host; the
  startup sweep and, separately, the real `goat2-host --claude-orphan-reaper` end the ping while an unrelated process
  survives (RED before: the ping survives).
- #5708: `Goat2BrowserHost.agentTabs.test.tsx` cases for the handoff (RED before), older tab closed, failed run, a
  later run, protected tabs.
- Gates as before.
