# Idle reclaim ends the engine's own tree, not a daemon the agent started

## Goal

goat-si/goat#8154: a Claude thread starts OrbStack, the turn ends, and two minutes later Docker is dead on the whole
Mac. Done when a planned idle reclaim ends the Claude engine and what belongs to it, leaves every daemon or app the
agent merely started, and every signal a sweep sends is in the log. A stop, a CLI that exits and a host that dies must
still clean up as #5694 asks.

## Baseline & Audit Evidence

Baseline `c51068e496c` (2026-12-31).

- Observed (macOS 27.2): `idle_reclaim_tests::an_idle_reclaim_ends_the_engines_tree_and_leaves_a_daemon_the_agent_started`
  on the baseline fails with four helper pids where there was one: a supervised daemon whose helper carries the marker
  is signalled and restarted until its supervisor gives up, the pattern in the issue's `vmgr.log`.
- Cause: `ClaudeSession` had no `shutdown_for_idle_reclaim`, so a reclaim ran the ordinary stop, whose marker sweep
  (`crates/goat2-engine-claude/src/process/orphans.rs:300` at the baseline) ends every process that inherited
  `GOAT2_CLAUDE_CLI_MARKER`.
- Other engines, read at the baseline: Codex, ACP (Antigravity included), Pi, Muse and OpenCode end process groups they
  made themselves. None searches the process table. Two other mechanisms do reach detached descendants when any engine
  stops: a Linux agent memory scope (`crates/goat2-engine-api/src/agent_memory_limit.rs:227`) and a Windows Job Object.
- GOAT 1 @916b5ccc1b2 ends a CLI's descendants by pid and start time
  (`apps/server/src/orchestration-v2/Adapters/ClaudeDescendants.ts`), never by an inherited variable. It samples the tree
  during a turn, so it also ends a job that detached meanwhile. That difference is intended: #8154 wants such a job kept.
- macOS facts, observed with a probe app and read in xnu `f6217f891ac0`: `open` hands the app the caller's environment.
  `p_orig_ppidversion` of such an app is launchd's `p_idversion` and survives reparenting and exec. `p_puniqueid` does
  not: an orphan that execs reads as launchd's child there.
- Homebrew's python runs from `Python.app` and Xcode's tools from `Xcode.app`, so "an executable inside an .app" does not
  tell a user's app from an orphaned MCP server.

## Decisions

1. A planned reclaim ends the CLI and its live descendants, in whatever group or session and whether or not their marker
   can be read. What had left that tree stays: nobody asked for a stop, and an engine with tracked background work is not
   reclaimed at all.
2. The tree is read while the CLI runs and before its input closes. Claude exits at the end of its input, and its
   children then look like any orphan. The read takes no arguments of any process and has no await in it, so a stop the
   host gives up on cannot lose it (2 to 3 ms with 1,077 processes). A CLI that already exited on its own is not a
   reclaim: it is cleaned up after as in decision 6.
3. The tree is written into the launch record (`reclaimed`: the boot, then pid and kernel identity). The host drops an
   idle stop after three seconds and can die in the middle; Drop, the reaper and the next host then keep to the same
   tree. If it cannot be written, the record is removed: a leak is better than ending what the agent started.
4. A record without its shell prefix is being made or removed. Recovery deletes it and ends nothing.
5. The members of a reclaimed tree are signalled one by one. An orphan that left the tree can still share a member's
   process group.
6. A stop or crash sweep still ends detached jobs, a server started with `nohup` or `colima start` included, as the issue
   asks. The one exception is what launchd itself started (`open -a`), which was never a process of the launch.
7. An exemption for programs under `/Applications` was planned and dropped in the plan audit: it is a guess, and it
   would leave a browser an MCP server started from there.
8. Each signal is logged as a warning, because the host logs warnings only by default. The reaper outlives the host and
   had no log: its stderr is now `reaper.log` beside the launch records.
9. On Linux the memory scope of an agent ends with it, for every engine. Before an idle stop the host therefore moves what
   left the agent's tree into a scope of its own with the same limits (`agent_memory_limit::keep_detached`). Codex does
   the same before its own idle clock ends it. A process that a command put into another scope stays in that one. The
   move gives an answer within ten seconds. If something could not move, the agent stays too and is looked at again.
   The new scope goes with the host service it is bound to, and under a host that is no service the next host sweeps it.
   Any other stop ends the whole scope of the agent as before. What was moved out earlier is beyond its reach, as on a
   Mac. The sweep of Claude by marker (decision 6) still finds it there.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat/e3066b03` | #8154 lane | `goat2-engine-claude` process sweeps | see the pull request |
| `fix/idle-agent-leaves-detached-work` | GOAT Apps wave 2 lane | decision 9, scopes of Linux | see the pull request |

## Verification Proofs

On macOS 27.2, arm64:

- The new and extended tests failed on the baseline sources for the reported reason, and pass now.
- Each of these mutations fails a test: signalling a member's whole group, ignoring `reclaimed`, sweeping a record without
  its prefix, forgetting found tree members, closing the input before the tree is read, skipping unmarked members.
- One-off run with a real background app started by `open` (not kept as a test, it needs a login session): an ordinary
  sweep spared the app and its child and ended the same program started directly.
- `goat2-host --claude-orphan-reaper` run on a scratch record: exit 0, one line with the pid, program name and signal.
- `cargo test --locked -p goat2-host-engines --test claude_host_crash --test claude_host_crash_reaper`: 6 passed (#5694).

For decision 9 on Linux (Ubuntu 24.04, systemd 255, x86_64, 2027-01-02, branch at `590bf80025d`). What needs scopes ran
as a unit of the user's systemd, outside the scope of an agent, with `GOAT2_TEST_REQUIRE_MEMORY_SCOPES=1`:

- A real host with a scripted ACP agent whose command leaves a program running with `setsid`, three rounds each. On
  goat2 `344167fc439` the program ended with the idle agent in all three. With the change it ran on in all three, in a
  second scope of the host, and the agent's own child ended with the agent. After the unit of the host ended, nothing of
  it was left.
- The unit tests of `goat2-engine-api`, `goat2-host-kit`, `goat2-host-engines` and `goat2-host-core`, all tests of
  `goat2-engine-codex`, and `agent_memory_limit_linux` pass, apart from two tests of `external_volume` that fail now and
  then on goat2 too. Clippy has no warning for these five crates.
- The journal shows the scope of Codex in its test, and 0.65 s later a second one for what its command left running.
- Each of these changes makes a test fail: no move before the idle stop of the host, and a move that failed while the
  agent ended all the same (both tried at `bda46acab45`, an earlier state of the branch). No move before Codex's own
  idle stop, no move in the default of a session, children of a moved process taken out of a scope of their own, no look
  at whether the agent still lives, and no look at the waiting commands of Codex.
- A user manager that does not answer, with 30 processes to move: given up after 6.0 s, whether `busctl` gives up by
  itself or never ends, and whether the new scope was there already. What had not moved stayed with the agent.
- The three new tests, 50 runs each beside 16 busy loops: 150 passed, the longest took 0.9 s.

NOT RUN: OrbStack itself (not installed on the test machine); a signed-in Claude turn in a packaged app. On Linux, an
agent with a real sign-in, and a host that systemd runs as its installed service.

## Open Gaps

- A Windows Job Object still ends detached descendants when an engine is reclaimed, for every engine. A process cannot
  leave its job, so this needs another way.
- On Linux a command that an agent runs through the host's own terminal (ACP client terminals) has a scope that ends when
  the agent releases the terminal. What such a command detached ends then, idle or not.
- On Linux a host that cannot read `/proc` at the moment of an idle stop, for example without a free file descriptor,
  takes that for nothing to move, and the whole scope ends.
- A process Claude starts only once its input has closed (a `SessionEnd` hook) and leaves behind is not in the tree and
  stays. GOAT 1 had the same edge: it read the tree before it told the CLI to exit.
- Why one of the five kills in the issue came after 60 minutes is unexplained.
