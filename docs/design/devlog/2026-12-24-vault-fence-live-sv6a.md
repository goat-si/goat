# Vault fence repairs and saved items (SV-6A)

## Goal

Repair the findings of the second review of the Vault fence, and let a person answer an agent's secret request with an item
they saved before. No agent runs behind the fence yet, and no session reports `FenceStatus::Enforced`. That is SV-6B.

Base: `3c7479401e`. Paths are below `crates/`.

## What changed in the fence

- **Links between data folders.** A name such as `~/.goat2-release` that leads into another data folder, or to a folder above
  one, is hidden itself, and nothing below it is shown. The host's own folder is refused when it leads into another one.
  On macOS every folder also has a name below `/System/Volumes/Data`. The plan now uses one name for both.
- **Terminal socket.** The policy names the `herdr-core` folders, and the launcher refuses when one is missing, a link or
  another user's. The host passes its own socket path to `hc server start` and `restart`. It ignores a `socket` in
  `~/.config/herdr-core/config.toml` that lies outside those folders, also after a restart. Terminals that GOAT opens get an
  empty `HC_SOCKET`. Otherwise a development host started in one would use the terminal server of the running GOAT.
- **Installation.** `install_paths` protects the whole install folder, so a version that an update adds during a session cannot
  be changed. A link that starts a host counts only when it leads into the installation.
- **Planted files.** Links and files in data folders other than the host's own can no longer stop later sessions, with the one
  exception under "Decisions". What cannot be shown stays hidden, also when another data folder cannot be read. A link there
  never makes a writable folder of the host's own read-only. The host's own folder still refuses.
- **Second names.** The launcher refuses when the host or the launcher has a hard link that the agent could write to.
- **Loader variables.** `LD_*`, `DYLD_*` and `GLIBC_TUNABLES` are removed before the launcher starts. `workflow.run` uses this now.
- **macOS.** Reading and inspecting the memory of other programs through task ports is denied too.
- The launcher is looked for beside the real host program first, also when the host was started through a link.

## What changed in the host

- **Port for agents.** Agent sessions get a loopback port of their own. It serves the MCP endpoint, the gateway of external
  MCP servers and upload addresses, and nothing else. The main port stays open to agents until SV-6B.
- **Memory.** Release builds turn off core dumps, `/proc` access (Linux) and debuggers (macOS) when the host starts. Before,
  this waited for the first Vault key.
- **MCP cache key.** It lies in `keys/mcp-lazy.key`. The old one is deleted with its records and not reused, because agents
  could read it.
- **Saved items.** `open_secret_intake` answers with `vaultChoices` and `vaultSkip`. An answer with the provider `local_vault` is
  resolved for the exact site of the request.

## Decisions

- Saved item names are only in the reply to `open_secret_intake`. The request is in the thread's log, which agents can read.
- Only the window of this computer and paired phones are offered items or may pick one. A linked machine, a temporary web
  session and a browser behind a proxy may not. Otherwise a linked machine could choose which saved value an agent gets.
- The vault holds one value per item, so sign-ins, cards and codes get `field_kind` and no items.
- A thread without `personalVaults` is offered nothing and gets nothing.
- Without the port for agents the host does not start. Agents would have no tools, and nobody would see why.
- The lookup has two seconds. After that the reply says `vault_locked`, because the card stays locked until it arrives. There is
  one lookup at a time for offers and one for picks, so that a key store that hangs holds two threads at most.
- `cache` stays hidden as a whole. Shown to every session, one agent could change the cached tool list of another. On-demand
  MCP servers get a folder per session in SV-6B.
- The starter commit `e47f225c89` was read and not merged. Only its listener is used. Its crash dump code repeated
  `goat2-host-secrets/src/process_hardening.rs`. Its engine start waits for SV-6B, because it records Enforced as soon as the
  launcher answers.
- A link from another data folder to a place outside all data folders still counts: the place is hidden, or read-only. An agent
  can plant one and so take a work folder from later sessions. Ignoring it would show the data of a GOAT whose folder a person
  moved to another disk. Secrecy goes first until SV-6B decides.

## Known limits

- Linux: a data folder whose disk is also mounted elsewhere stays readable under that other path. This is older than SV-6A, and
  the checklist has it as a condition for Enforced.
- `automatic_vault_use_allowed` returns true, as before. Automatic use is off because `secret.fetch` asks a person each time.
  SV-6B has to connect it to the fence.
- The apps show saved items only when the host announces `host_status.secretIntake`. It does not yet. SV-5 connects that and
  makes the phone apps read the two fields.
- An agent that is not fenced can read the token in `host.json`, connect as the window of this computer and answer its own
  request. Picking an item is as safe as typing one until SV-6B closes that.
- In a data folder that is not the host's own, a secret saved later through a link that led nowhere when the session started
  can be visible to that session. A refusal there would let an agent stop every later session.
- An `HC_SOCKET` in the host's own environment still counts. SV-6B must refuse the fence when it lies outside the required folders.
- A person who set another `socket` in `config.toml` gets a new terminal server at the usual place. Terminals in the old one keep
  running there, and GOAT does not list them.

## Proofs

- macOS 26.6.2 arm64 (mac-studio), live: see "Checks".
- The live tests did not work on this Mac at first. launchd holds back jobs that start on load, and Rosetta is missing. The
  tests now ask launchd for the start and name the processor type, so that the unfenced control works.
- Tests that failed before the fix: a link into another data folder, a link above the own folder, the own folder inside another
  one, planted files, a link through `/System/Volumes/Data` (plan and live), an unreadable data folder, and a link that
  makes the host's own worktrees read-only.

## Checks

On mac-studio, macOS 26.6.2 arm64, with `goat2` at `f3d262c8ad` merged:

- Live Seatbelt tests (`cargo test -p goat2-sandbox --test vault_fence_macos`): 12 passed.
- Tests of the changed crates: all passed except those below. `goat2-host` ran with `--lib`, `serve_first` and
  `remote_thread_view` only (145 passed).
  - `rejects_home_dir_and_symlink_to_home_in_write_paths_even_without_home_env` in `goat2-sandbox` fails on this Mac without
    these changes too (3 of 3 runs on `3c7479401e`).
  - The hub test `three_voter_cluster_enforces_…` and `wire_budget_scenarios` each failed once in the full run and passed 3 of
    3 times alone.
  - Three terminal tests expected no `HC_SOCKET`. They were adapted and pass.
- The smoke test against the real terminal server (`hc` 0.1.22): passed, with an empty `HC_SOCKET` in the shell.
- After merging `ef4206e062`: Clippy, the live Seatbelt tests, the library tests of `goat2-host-secrets` and `goat2-sandbox`,
  `serve_first` and `remote_thread_view` passed again.
- The saved items on the card, from the host's reply, in light and dark: `SecretSurfaces.browser.test.tsx`, 10 passed.
- Clippy for the workspace, formatting, line budgets, parity, the list of secret readers (46 rows), web card tests and web type
  check: passed.

## Reviews

Two rounds by an independent Opus 5.6 reviewer.

1. `09c0b9ba86`: failed with one P1. macOS has a second name for every folder, and a planted link through it showed hidden
   folders again. Fixed in `a712ce2288` with the P2 and P3 findings.
2. `a712ce2288`: passed. 192 fenced probe runs with other names and links kept every hidden file closed. Its P3 findings are
   fixed in `77dd15ae1c`. Its P2 finding, a second mount of the same disk on Linux, is older and is on the SV-6B list.

NOT RUN: a fenced program on Linux, crash dump protection in a release build, a real read of another program's memory, a key
store that hangs or asks a person, Windows, the phone apps, the other integration tests of `goat2-host`, and the `ci:*` jobs.
