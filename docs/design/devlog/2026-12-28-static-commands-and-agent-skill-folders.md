# Markdown commands in provider rows, and each ACP agent's own skill folders

## Goal

Close the first two open gaps of [2026-12-28-host-skills-multi-harness-parity.md](./2026-12-28-host-skills-multi-harness-parity.md):

1. The slash commands that people and projects keep as Markdown files are offered in the composer.
2. A Devin, Copilot, Oh My Pi or Kimi thread searches its own skill folders before those of other harnesses.

## Baseline

Base `6fb06edf28`. New tests in `crates/goat2-host-core/src/providers/harness_files_tests.rs` build a whole
`Host`. Five of six failed there. The sixth checks that an agent of no known harness keeps the shared order.

- No row had a command from a file.
- With a skill of one name in `~/.claude/skills` and in each agent's folder, all four agents got Claude's: in
  the row, in the folder's list, in the text of a turn, and first among the folders given to the session.

## Decisions

- `goat2-host-engines` names the harness (`ProviderInstance::harness_driver`), because it holds the agent id.
  `goat2-host-core` asks `Providers::harness_of` when it starts a session and when it prepares a turn.
- One listing, `HostLists`, holds the skills and the commands the host reads from files. Every place that
  read the skills reads both: the check of a provider, the check of a folder, and the reload after a change.
- What a driver or a live session listed is never replaced. Commands from files follow it, under names it does
  not have. They are added when the row is published, so the saved catalogs keep only the driver's list.
- A file named `compact` is not offered. Clients take that name as the driver's own way to compact a chat.
- Codex prompt files are not offered, and `list_static_commands` no longer reads them. Observed with
  codex-cli 0.180.0, a scratch `CODEX_HOME` and a local model endpoint: `codex app-server` sent
  `/prompts:draft hello` to the model as typed and did not read the file.
- The person's own commands are offered only to an account that reads the shared home. An account beside the
  default one, one with `homePath`, or one whose variables move the home gets the project's commands only.
- An untrusted workspace gives no command of its own. The person's commands stay. What a driver or session
  reports there is filtered too: a name that one of the project's own files gives is dropped, unless the
  driver also lists it outside the folder. Only the existence of a file is checked, nothing is read.
- A settings write takes the files' commands off the row at once, and a listing that began before it is
  thrown away, because the new settings can name another home.

## Review

One independent read-only review (Codex `gpt-6.1-terra`, xhigh) of the first version. No P0. Two P1 and one P2,
all confirmed in the code and fixed:

- P1: commands of an untrusted workspace still came through the driver's own lists (check of a folder, live
  session, saved list after a restart). This was so before this change as well.
- P1: file commands of the shared home stayed on a row after its account got another home, and a listing
  already running could put them back.
- P2: the listing for a folder had no time limit. It has the same one as the other checks now, and the last
  lists stay when it runs out.

The fixes were tested and were not reviewed again.

The first version also made `an_open_attempt_outlives_a_new_email_of_the_account` fail in about one of four
runs: the new listing gave up its turn even with nothing to list, so two checks could overtake each other.
It returns at once now. 50 rounds of the four affected test groups under full CPU load had no failure.

## Open gaps

1. Command folders are not watched. A new command appears with the next check of the provider or folder, or
   when a skill changes.
2. OpenCode's commands were in its rows before this change, and the engine sends a chosen one as text of the
   prompt (`crates/goat2-engine-opencode/src/v2/session/turns.rs`). Whether OpenCode expands it there was not
   checked, because OpenCode is not installed on this machine.
3. A session in a folder that no client has checked yet shows the person's commands only, as with skills.
4. In an untrusted workspace a reported command is recognised by its file or folder name. One that a project
   gives in another way, such as a skill whose `name` differs from its folder or a plugin of the project,
   stays in the list when the driver reports it.

## Verification

The delivery report and the pull request body record the commit and its gates.

NOT RUN: Windows and macOS builds, a packaged app, a live session of Claude Code, Grok, OpenCode, Pi, OmO,
Devin, Copilot, Oh My Pi or Kimi.
