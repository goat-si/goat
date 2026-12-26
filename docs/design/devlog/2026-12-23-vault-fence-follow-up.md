# Vault fence follow-up (SV-6)

## Goal

A full-access agent cannot reach GOAT's saved secrets, settings or host port. Only then may GOAT use a saved secret
without asking a person. Until every item below is closed, no session may report `FenceStatus::Enforced`.

**State on 2026-12-26: done.** All three parts are on `goat2` (#7362, #7403, #7452). A person can turn the fence on, and it is off by default. The boxes that are still open are limits on Linux, where no session
counts as enforced, or work outside SV-6B. Section 11 has the decision about sessions without the fence and what was not run.

Baseline: `55e680687c`. Paths are below `crates/`, and `dispatch` means `goat2-host-mcp-dispatch/src`. All of it comes from
reading code, unless it says otherwise.

Ticked items are done in SV-6A. See [its entry](2026-12-24-vault-fence-live-sv6a.md). The rest is SV-6B.

## SV-6B, decisions and corrections (2026-12-24)

Decided by the coordinator:

- The fence is a setting that only a person can change, off by default. While it is off, nothing changes and saved secrets ask a person.
- While it is on, everything GOAT itself starts from files an agent can write runs behind the fence. Shell startup files, LaunchAgents and systemd user units are read-only for fenced agents. What a person starts outside GOAT is a limit.

Found by reading the code at `d3b10e6e8c`, in addition to the table in section 2:

- Row 19 is not a route. Only tests use the stdio pool. The provider's program starts external MCP servers, so they inherit its fence.
- Row 17: a project's check runs after every completed run, without a tool call, on files the agent wrote.
- `thread.diff` follows `core.worktree`, and the review list copies the file git names as its index. Both can lead to hidden files.
- GOAT starts provider programs itself for version, sign-in and model checks. An agent can replace a program in a user folder.
- The launcher, `ps`, `lsof` and `ssh` are looked up on `PATH`.
- Desktop, Chrome extension and Aside tabs can open the host's port.
- A fenced program may be able to send key presses to other windows. Nothing covers this yet.
- The macOS service swap, both rollbacks and the signed updater also switch versions.

Limits that `Enforced` does not cover: unfenced agents on the same account, which can also change the setting; accounts whose sign-in is in the system store, such as Claude on macOS; programs that already run; ssh to this or a linked machine; project secrets that a project script receives; and startup files that do not exist yet on Linux.

## 1. Open findings in the fence itself

From the second security review of `9c2ac23346`.

- [x] **High.** A link planted as another data folder, for example `~/.goat2-release` to `~/.goat2/claude-home`, gets the
  allowlist, so parts of a hidden folder are shown again (`goat2-sandbox/src/vault_fence_plan.rs:77,210`). Hide the link and
  allow nothing below it when it leads into another data folder.
- [x] **High.** GOAT's terminal socket can appear during a session, when `herdr-core` did not exist at the start or when
  the agent sets another path in `~/.config/herdr-core/config.toml`. Make both folders first, refuse without them, and
  start the terminal server with a fixed path.
- [x] **High.** An update adds a new version folder that a running agent can change. Protect the whole install prefix.
- [x] End fenced sessions before an update switches links. On Linux the switch also removes the protection of the link in a
  running session.
- [x] A planted link or file can make every later session refuse.
- [x] A link planted in or as another data folder can still take a folder away: a work folder that `~/.goat2-release` leads
  to is hidden, and one that `~/.goat2-release/skills` leads to is read-only. A person may have moved the folder there, so
  this needs a decision. On Linux a session in the hidden work folder does not start.
- [x] (Done: the fence covers the other name or refuses, `goat2-sandbox/src/linux/vault_fence_mounts.rs`.) **Before Enforced.** Linux: when the disk of a data folder is also mounted elsewhere, for example `/home` as
  `/data/home`, the folder stays readable there (`goat2-sandbox/src/linux/vault_fence_enter.rs:209`, from reading). Read
  `/proc/self/mountinfo`, and refuse or cover the other name too.
- [x] The launcher trusts `LD_*`, `DYLD_*` and `GLIBC_TUNABLES`. The host has to remove them.
- [x] A hard link to the launcher or host stays writable.
- [x] macOS: also deny `mach-task-read` and `mach-task-inspect` for other processes.
- [x] macOS: test a real read of another program's memory.
- [x] No CI job starts a fenced program on Linux. One with `GOAT2_REQUIRE_USERNS=1` is needed.
- [x] `resolve_launcher_binary` does not resolve links, so a host started through `~/.local/bin` may not find the launcher.
- [x] Refuse the fence when the host's own `HC_SOCKET` lies outside the required folders.

## 2. Ways to make the host act for a fenced agent

| # | Tool | Where | What it reaches | Fix |
|---|---|---|---|---|
| 1 | `process.run` | `goat2-host-terminal/src/bg_process.rs:383,754` | any command | start through the fence |
| 2 | `worktree.handoff`, `worktree.restore` | `goat2-host-worktree/src/worktree/setup_script/run.rs:161` | setup script from the agent's own `goat.json` | start through the fence |
| 3 | `schedule.*` with `gateScript` | `goat2-host-scheduler/src/gate_script.rs:117,243` | any command, later | start through the fence, and store the fence state with the task |
| 4 | `terminal.open`, `.write`, `.restart` | `goat2-host-core/src/core/mcp_terminal.rs` | a shell | refuse in a fenced session |
| 5 | `thread.launch`, `task.create`, `thread.start`, `thread.set_model`, `ssh.thread_launch`, `bot.*` | `dispatch/core/mcp_ops/thread_start.rs:448` | a child on another provider or in a lower mode, without a fence | decide, suggested: refuse a child without a fence |
| 6 | `screen.run` with `screen.app()` | `goat2-host-cua/src/cua/desktop/launch.rs:21` | typing into a terminal window | refuse, or allow a list of apps |
| 7 | `worktree.status` and other worktree tools | `goat2-host-worktree/src/worktree/git.rs:339` | git hooks, filters and fsmonitor from the repository | start git through the fence |
| 8 | checkpoints, without a tool call | `goat2-host-checkpoint/src/checkpoint/capture.rs:390` | git clean filter | start git through the fence |
| 9 | `ssh.host_add`, `ssh.host_prepare` | `goat2-host-service/src/ssh/host_key.rs:354,493` | `Match exec` and `ProxyCommand` from `~/.ssh/config` | refuse |
| 10 | the managed browser | `goat2-host-screen/src/direct_cdp/process.rs:98` | its debugging port on loopback | use the debugging pipe |
| 11 | program lookup at many places | `goat2-host/src/main.rs:214` and others | `PATH`, shell and git settings the agent can write | decide |
| 12 | `slack.upload`, `discord.upload`, `telegram.upload` | `goat2-host-channels/src/slack/tools_exec.rs:415` | any file | refuse data folders |
| 13 | `ssh.host_prepare` with a file | `goat2-host-service/src/ssh/host_prepare.rs:410` | copies a local file away (suspected) | refuse |
| 14 | `workspace.*`, `docs.read` | `dispatch/core/mcp_ops/workspace_files.rs:48` | other data folders, the install folder | refuse those paths |
| 15 | `media.*` with `outputPath` | `goat2-host-media-gen/src/save_path.rs:69` | writes there | refuse those paths |
| 16 | attachments, `artifact.push` | `goat2-host-ports/src/mcp/agent_attachments.rs:104` | `~/.goat2-release` | refuse those paths |
| 17 | `project.*` with `scripts` | `goat2-host-projects/src/projects/scripts/runner.rs:141` | a stored command | decide |
| 18 | `provider.add` with a home or address | `dispatch/mcp/provider_lifecycle/instances.rs:46` | a CLI with the agent's settings (suspected) | refuse |
| 19 | external MCP servers | `goat2-host-mcp/src/mcp/stdio_pool/transport.rs:34` | an approved server runs without a fence (suspected) | decide |
| 20 | `workflow.run` with `loopback_only` | `goat2-host-projects/src/workflow_access.rs:18` | the host's port | refuse the host's ports |
| 21 | `html.render`, `html.preview` with `path` | `goat2-host-assets/src/html_render/mod.rs:460` | HTML and images in other data folders | refuse those paths |
| 22 | no tool | `~/.zshrc`, `~/Library/LaunchAgents`, `~/.config/systemd/user` | a file the agent writes runs later without a fence | decide |

Places where several fixes fit:

- Refuse by session in `Service::call_inner` (`goat2-host-mcp/src/mcp/call_pipeline.rs`), which sees every MCP call.
- One function in `goat2-engine-api` that starts a process behind the fence, for 1, 2, 3 and 17.
- `PrivateData` (`goat2-host-ports/src/mcp/workspace_path.rs:103`) with all data folders and read-only paths, for 12, 14, 15, 16
  and 21.

Not checked: Windows, the desktop app's own browser, helper ports of `device.*`, git and `gh` calls of `pull_request.*` and
`project.clone`, and what a remote machine can do back to this one.

## 3. What the host has to do

- [x] At its start: make missing default data folders and both `herdr-core` folders, refuse default folders that are links
  into another data folder, record all of them once with `FenceDataDir::record_all`, and ask the launcher once whether this
  machine can fence. Keep only an answer about the machine, never one about a path.
- [x] Before each session: make `artifacts` in the thread folder, `agent-downloads` and the provider home.
- [x] Give agents a loopback listener that serves only MCP and attachment upload addresses.
- [x] Deny the main port. Device tools still return addresses on it (`dispatch/mcp/device_dispatch.rs:797`).
- [x] Keep the host's memory out of crash dumps.
- [x] Restart a session whose access mode changes.
- [x] macOS: Claude signs in through the Keychain, which the fence blocks. Report such sessions as unavailable.
- [x] Move `cache/mcp-lazy/key`.
- [x] Give each session a cache folder of its own for on-demand MCP servers. `cache` itself stays hidden, because one agent
  could change what another session reads there.
- [x] Let people pick a saved item for a request.

Shipping the launcher also makes `workflow.run` work in packaged builds. It failed before, unless a launcher was on the
`PATH`. On macOS a run with `loopback_only` and no port list can reach the host's port (route 20). A list of ports may name
it too. Outside full access a person approves each run. In full access, the default, it runs without asking unless it asks
for paths outside the workspace. Such an agent is not fenced and can reach that port without `workflow.run` as well. Linux
and Windows refuse `loopback_only`.

Unfinished code for the engine start, the agent listener and the crash dump protection is on the branch
`feat/secret-vault-6-agent-fence`. It is not reviewed.

## 4. Proofs so far

- macOS 27.2 arm64, live at `6947ee7881` (reported by the coordinator): 9 of 9 tests passed with
  `cargo test -p goat2-sandbox --test vault_fence_macos`. They cover `launchctl`, `open`, `ps`, `lsof`, the Keychain, the
  host port and the hidden files. An earlier run at `55e680687c` failed the `lsof` test because the fence was too strict.
- Linux: port, process and seccomp rules ran live.

- Linux 6.12 x86_64 with Landlock 6, live at `797c599885`: fenced starts with their real mounts, 28 tests passed. The
  tests for a second mount fail when that code is turned off.
- macOS input, live at `8e1b8165a4` with the Accessibility permission (reported by the coordinator): 2 of 2 tests passed
  with `cargo test --locked -p goat2-sandbox --test vault_fence_macos_input -- --include-ignored --test-threads=1`. Key
  presses, button presses and text from a fenced program did not arrive. The same input without the fence did.
- macOS at `8e1b8165a4`: Clippy for the changed crates, the fence tests of `goat2-sandbox`, `goat2-engine-api`,
  `goat2-host-kit` and `goat2-host-projects`, the library tests of `goat2-host-core` and `goat2-host`, and two tests
  with the real launcher passed.
- macOS with the protection of shared libraries, on `13f5d61d48` and the test fix that follows it: Clippy for the four fence
  crates, 299 library tests of `goat2-host-projects`, the tests of `goat2-host-kit` and `goat2-engine-api`, the library,
  launcher and `vault_fence_stdio` tests of `goat2-sandbox`, and four tests with the real launcher passed.
- Linux 6.12 x86_64, glibc 2.39, the same code: the four fence crates and the four tests with the real launcher passed after
  seven differences from the loader of glibc were fixed, among them `/etc/ld.so.cache` and `/etc/ld.so.preload`, which GOAT
  did not read. For 474 programs and libraries of that machine GOAT now knows every library that the real loader takes, and
  refuses 17 of them. In six layouts a fenced program could not make a protected program load another library. NOT RUN:
  aarch64, musl, glibc before 2.37, a real Homebrew or `aws` on Linux.

Failing tests that are not from this work:

- On a busy Mac two `git clone` tests in `goat2-host-projects` can fail with "the stub never started". Alone they passed 6 of
  6 runs.
- Seven `stdio_pool` tests in `goat2-host-mcp` fail on macOS, also on `goat2` at `2634dfb309`. Their mock server uses
  `\|` in a `sed` pattern. The `sed` of macOS does not know it, so the server never answers.
- Up to four tests in `goat2-host-engines` (`binary_identity`, `install_recipes`) fail now and then on a busy Mac. In 30
  alternating runs each, `goat2` at `2634dfb309` failed 11 times and this branch 9 times, with the same tests. Temporary
  logging showed that each failed probe reached its limit of 2 seconds. macOS is slow to start a script that was just
  written.

Open:

- [x] Linux: a service that starts, or starts again, during a session is not hidden, because only what exists at the start
  can be covered and a cover goes away with the name it lies on. macOS refuses the names themselves. GOAT now looks at
  every hidden name before each turn, MCP call and automatic use of a secret, and makes tmux's folder and its own terminal
  folders before each session starts.
- [x] That look does not stop a hostile agent. It can move the new socket to another name before GOAT looks, and may be able
  to make a service start again itself, because the fence allows signals to other processes. So a session on Linux never
  reports `Enforced` (`LaterServicesReachable`), and GOAT asks before it uses a saved secret there. The fence is still put
  up. For `Enforced` on Linux, the whole runtime folder and the container folders would have to be covered and signals
  limited to the session (`LANDLOCK_SCOPE_SIGNAL`). Covering the runtime folder also takes away gpg-agent and sound. And
  the tests with the real fence have to run.
- [x] GOAT starts a program without the fence only when it was recorded as the setting was turned on, or lies where agents
  cannot change it. That holds for full paths too, and still after the host starts again. A recorded program that is gone
  or cannot be protected when something starts behind the fence is dropped from the list. Shims of version managers are
  refused, because their own settings choose the program. The same rule holds for the homes of accounts whose sessions run
  without the fence.
- [x] The interpreters are protected from the start, and a session no longer counts as enforced after the setting goes off.
- [x] Links and names that an agent prepares no longer stop later sessions: a link in place of a folder it may write to
  (macOS), and on Linux the name of a container service that leads to a folder the session needs, and many `wayland-*`
  names. On macOS a session is refused when a container service lies in a folder that holds its work folder, because the
  service would stay reachable.
- [x] **Claude on macOS runs without the fence, and reads hooks and commands from the work folder, where a fenced agent can
  leave one.** Decided on 2026-12-24 and built: with the setting on, GOAT starts Claude with `--setting-sources user`. In
  Claude Code 2.1.353 this stopped the project's hooks, MCP servers, commands, skills and `apiKeyHelper`. When the flag is
  given twice the last one counts, so GOAT puts its own last and refuses a person's. The home of the account becomes read-only
  for fenced agents. If something in a project cannot be turned off, the session is refused.

- [x] **Other access modes read the same home.** A fenced Codex agent can write to its account's home. A later session of the
  same account in another access mode runs without the fence and reads it, also files that name commands. The files that name
  commands have to be read-only for the fenced session, or such a session has to be refused. This has to be settled before
  activation.
- [x] **Shared libraries.** A program that runs without the fence loads libraries, and with Homebrew these belong to the user.
  When a recorded program lies in a Homebrew prefix, `Cellar`, `opt`, `lib`, `etc` and `Frameworks` are read-only for fenced
  agents. Elsewhere the libraries that a program names are found and protected, or the program is refused. Limits: libraries
  a program opens by a name in its code outside Homebrew, and an optional module that is missing and that an agent puts in a
  `node_modules` folder further up. While the setting is on, `brew install` fails for fenced agents.
- [x] **Two limits of the library protection on Linux.** When `/etc/ld.so.conf` lists a folder of the user, an agent can add a
  library there that counts after the administrator's next `ldconfig`. And a provider that bun installs together with
  `sharp` is refused, because a folder that `sharp` lists does not exist and an agent could make it.
- [ ] Programs that a fenced agent leaves running in the background are not known to GOAT. They cannot change what was
  recorded before, and they can change what is installed or recorded later. macOS: done, see section 10. Linux: open.
- [x] **The settings of the accounts choose what is protected.** With the setting on, GOAT reads the provider accounts before it
  starts its first program (`crates/goat2-host-engines/src/providers/fence_choices.rs`). Programs, scripts and homes that the
  settings name by a full path are written down before the login shell runs, names after it, on the `PATH` it gives. An
  account that leads to something agents can change is refused by name, and so is one whose driver does not say which files
  it reads (all but Codex and Claude) and a Codex account in the Keychain that shares its home with one that runs fenced.
- [x] **Only the person changes what an account runs or reads.** While the setting is on, a new program, home, argument,
  variable or address of an account is saved only when it came from the window of this computer
  (`crates/goat2-host-engines/src/providers/fence_change.rs`). The socket marks such a command
  (`crates/goat2-engine-api/src/vault_fence/own_device.rs`). Linked machines, browsers behind a proxy and agent tools are
  refused with a reason. The change counts at once, and the answer says why when it does not. A phone could not change
  accounts before either.
- [x] **Installs and updates by GOAT.** Nothing fenced runs or starts meanwhile, and afterwards the program counts again. A new one
  counts when the person started the install on this computer. This covers the installers of the providers page and the
  update of the command line tools in the fleet updater.
- [x] (A limit, by the decision in section 11.) **The command line tool counts as the window of this computer**, because it reads the host's token from `host.json`. A
  fenced agent can read neither that file nor reach the port. An agent without the fence can do both.
- [x] (Done in part 3: such servers run behind the fence, section 11.) An MCP server that a linked machine adds to this one's settings names a command, and nothing checks it. A session of Claude
  on macOS would start it without the fence.
- [x] What GOAT installs for an ACP agent from the registry is not written down. Those agents do not run without the fence
  once sessions of other providers are refused.
- [x] (Done in part 3 with the limits in section 11.) **What the settings files of Codex and Claude name themselves** is not followed: a hook, an MCP server, `notify` or a
  `-c` launch argument can start a script that lies where agents work. The files are protected, that script is not.
- [x] (Section 10: the person's Git settings are read-only and `core.fsmonitor` is off. Other commands that `.git` of the project names
  stay a limit, as do all project files that a session without the fence runs.) **Git in a start without the fence.** `~/.gitconfig`, `~/.config/git` and `.git/config` in the work folder can name
  commands, and a fenced agent can write all three. Claude on macOS runs git there. This is from reading the policy and has
  not been measured.
- [x] Nothing asks `account_refusal` yet. Every start of an account without the fence has to, and has to pass on its
  arguments and homes.
- [x] **Providers without a fence.** Decided on 2026-12-24: while the setting is on, full-access sessions of every provider
  except Codex (behind the fence) and Claude (without project settings) are refused with a reason, because a fenced agent could
  leave settings or commands for them in the work folder. Running the others behind the fence comes in later PRs. Each needs
  an answer to four questions: where its sign-in is, which home it uses, what it reads from the work folder, and a live test.
  - [ ] Grok
  - [ ] OpenCode
  - [ ] Cursor
  - [ ] Pi
  - [ ] Muse, which GOAT starts with `--trust-workspace`
  - [ ] fx
  - [ ] Antigravity
  - [ ] ACP agents from the registry and local ones
  - [ ] Codex with its sign-in in the Keychain
- [ ] **Sending a saved item to another machine without asking** (`allowCrossMachineAutoTransfer`, from #7193) stays off. The
  machine that has the item cannot check whether the fence of the other one is up. This is not part of SV-6B.

Linux with the real fence, live at `2e1fb73648` (kernel 6.12.115, x86_64, Landlock 6, user namespaces required): 187 tests of
`goat2-sandbox` passed in 10 of 10 runs, both tests that start the real launcher passed, and so did `goat2-host-projects`
(225) and `goat2-host-kit` (475). Measured there with sockets of our own:

| What happens outside while a fenced program runs | Can it reach the socket? |
|---|---|
| A socket is made in a folder that was covered at the start | no |
| tmux starts in its folder, which existed at the start | no |
| A socket is made at a name that was free at the start, also when it is renamed later | yes |
| A covered socket or folder is deleted and made again | yes |

A fenced program there can also end other programs of the same user. Both are reasons why Linux never reports `Enforced`.

NOT RUN: Linux on aarch64, kernels with Landlock below 6, real container and display services, and the packaged app.
## 5. Handover (2026-12-25)

The host side of SV-6B is complete, and `VAULT_FENCE_READY` is still false. So the setting does nothing yet and no session reports
`Enforced`. Section 6 says what has to happen before that changes.

DONE

- Phase 1 and 2: the fence itself, the host side, second mounts and planted links on Linux, the guard for data folders.
- Phase 3, step 1: programs, homes, libraries and arguments that run without the fence are written down and protected, the
  provider accounts are read before the first start, and only the person's own device changes them.
- Phase 3, step 2, commands: `process.run`, setup scripts, project scripts, gate scripts and the login shell run behind the
  fence. System programs are no longer looked up on `PATH`.
- Phase 3, step 2, files: uploads, `workspace.*`, `docs.*`, `repo.map`, media, attachments, `html.*`, `thread.diff` and new
  work folders refuse hidden folders for a fenced agent.

REMAINING

- [x] **Git and gh.** Every start of git and gh for a repository runs behind the fence, whoever asked, and so do the forge
  helpers that hold a token. A folder with a token is visible to its own start only. macOS now compiles a profile once and
  applies it often. The launcher still works out the rules itself and takes the compiled form only when the SHA-256 of its own
  text matches, so a changed link or folder leads to a new compile. No rule was dropped. `git status`, 500 secret files, 200
  runs, release build, macOS 26.6.2 on arm64, load 38 to 52:

  | Start | median | p95 | with a full set of providers, median | p95 |
  |---|---|---|---|---|
  | no fence (before, after) | 23.1, 17.1 ms | 32.0, 25.1 ms | 15.9, 13.2 ms | 21.8, 14.3 ms |
  | fence, text compiled each time | 89.7 ms | 102.8 ms | 83.7 ms | 126.7 ms |
  | fence, compiled before | 42.3 ms | 52.8 ms | 33.2 ms | 40.2 ms |

  So the fence adds 17 to 25 ms at the median and 18 to 28 ms at p95. The limit of 30 ms at p95 stays. The first start in a
  work folder still pays for a compile. A sign-in that is only in the Keychain does not work for git and gh, and the
  message says so.
- [x] Browser and desktop. The host's ports are blocked in every tab on every host name, also after a redirect. The headless
  browser listens on no port while the fence is on, and one that already listened ends when the fence goes on. A browser that
  agents could change is not used, and neither is an outside browser tool. `screen.app()` is refused for fenced threads.
- [x] **The simulator service was a way out, measured on macOS 26.6.2.** A fenced program could ask it to start another one,
  and that one read a file the fence hides. The profile now denies that service and three similar ones, and the simulator's
  app folder is read-only. `crontab` and `at` do not start behind the fence.
- [x] Other programs: `aws`, `op`, device tools, the helpers that keep the machine awake and the Pen supervisor run without the
  fence only when agents cannot change them. ssh runs behind it.
- [x] A test that lists every program start of the host with a reason (`crates/goat2-host/tests/vault_fence_starts.rs`). It finds the
  places and does not prove that each of them asks.
- Limits: in the person's own Chrome one request can reach a blocked port before the tab closes. Programs of the person that take
  commands over a socket of their own, such as a terminal with remote control or an editor server, are not covered. Building
  an app for the simulator from a fenced session may fail, which was not measured.
- [x] Engines: Codex through the launcher with the MCP-only listener, Claude with `--setting-sources user` last, every unfenced
  start asks `account_refusal` and passes its arguments and homes.
- [x] Codex home: a session works with its settings read-only (measured with 0.179.0 on macOS, a fake model and no sign-in). Codex
  marks a project as trusted by itself, so sessions in other access modes then start the MCP servers of the project's
  `.codex/config.toml`. Passing `projects={"<path>"={trust_level="untrusted"}}` turned that off in every mode tried.
- [x] Phase 4: refusals by tool, `workflow.run`, `project.clone` with a target folder, marks on child threads and schedules, restart
  when the access mode changes, refusal of other providers.
- [x] Phase 5: fenced sessions end before an update switches links.
- [x] Phase 6: `automatic_vault_use_allowed` reads the real status, live tests. The setting has no switch in the
  app yet, because it would do nothing. The switch and its text come with the activation (SV-6B-2).
- [x] An independent review of the whole branch, see section 6.

Verified on macOS 26.6.2 for git, browser and programs: Clippy of the changed crates with `-D warnings`, their tests, 34 tests with the
real launcher in `goat2-sandbox` and 14 in `goat2-host`, ratchets with unchanged limits, parity and discipline. Four tests fail there for
other reasons, in code this branch does not change: an upload path test (`/var` against `/private/var`), an HTTP test (a
refused connection arrives as a timeout), a sandbox test without `HOME`, and under load a checkpoint test with a 250 ms limit.

The state of the merged tree is in section 7.

## 6. Review of the whole branch (2026-12-25)

Two independent reviewers (Opus 5.6, high) read the branch at `24f1219fb4` and found one P0 and six P1. All are fixed, and every
fix that can be tested on macOS has a test that fails without it.

| Found | Fixed |
|---|---|
| P0: the check for updates of the command line tools started every program with the name of a runtime from the login shell's `PATH` | On this machine the check runs behind the fence. It gets the record of the login `PATH` in its text, because nobody reads the data folder there |
| P0, second half: an update ran npm, bun and others from folders in which agents work | It runs only programs that count as unchanged since the fence went on, else it is refused with the reason |
| P1: a planted `gh` or `git` got a saved forge token | `gh` and `git` are written down when the fence goes on. A start with a credential takes that one or the system's own, and finds only unchangeable programs on its `PATH` |
| P1 (Linux): the look for updates kept its own session alive, so no update could begin | It holds a weak link to the session |
| P1: `thread_group.spawn` and `continueFrom` passed the rules for other machines and threads without the fence | Each task is checked like `task.create`, and `continueFrom` like `thread.send` |
| P1: full access chosen during a start gave a turn without the fence | The decision is compared again when the start is done, and a thread that a fenced agent made is asked before every turn |
| P1: `screen.phone()` was open, and a simulator shares this Mac's network | Refused for fenced threads, here and on other machines |

Found while fixing: `~/.npmrc`, `~/.bunfig.toml` and `~/.curlrc` are open to agents and can name another registry or shell. Installs and
updates by GOAT run without the fence, so they read none of them now. Only the `prefix` of npm is taken over. A private registry or a
proxy in these files does not count for them while the fence is on.

Also found: `/usr/bin/git` on macOS starts the program that `xcrun_db` in the user's temporary folder names, and a fenced agent could
write that file. So a program outside the fence, such as Claude, would have started an agent's `git`. The file is read-only for
fenced agents now. Measured on macOS 26.6.2: git works behind the fence with it, with and without an entry in the file. When an
entry is missing, git looks for it again each time (2.5 s for a full look, with messages on its error output) until git runs once
outside the fence. That can happen after the system cleared the folder. GOAT does not start developer tools by itself to avoid it.

Consequences while the fence is on:

- Updates in GOAT are refused for tools from Homebrew and Vite+, because agents can change `brew` and `vp`. The message says so.
- An agent cannot detach a thread from the one that started it.
- An update of GOAT also ends commands that agents left in the background. The signed updater checks the release first.
- When `gh` comes from Homebrew, its packages are read-only for fenced agents, as with node before.

Left as it is, on purpose: a post on a board, like a report to another machine, can wake a thread without the fence. The wake holds only
numbers that GOAT wrote. What the agent posted is read there as data, never as an instruction.

### Closing reviews of the merged branch

Two more independent reviewers (Opus 5.6, high) read the branch at `3bd59df83c` and found one P0 and seven P1, all on routes that the
review before had not named. The feature was off all the time.

| Found | Fixed |
|---|---|
| P0: `thread.launch` with `linked: false` made a thread that nobody knew as started by a fenced agent | Refused for fenced agents |
| P1: a side chat was not known as made by a fenced agent, and that knowledge depended on what the maker was later | When a thread is created, GOAT writes down that its maker ran behind the fence, in a file that agents cannot reach. Side chats count too |
| P1: after a usage limit a fenced thread moved by itself to an account without the fence | It moves by itself only to an account whose sessions run behind it |
| P1: the port for agents took the token of a program outside GOAT, whose calls have no fence rules | Such a token is refused there while the fence is on. The main port takes it as before |
| P1: the folder of npm was on the `PATH` of installs, and an agent could put its own `node` beside npm | Installs find npm and its interpreter through small scripts in a private folder, and nothing beside them |
| P1: the npm repair step started the program that was already there | No repair step while the fence is on |
| P1: ssh to other machines ran without the fence in the updater, and its settings can include files of an agent | It runs behind the fence |
| P1: a bun update installs what the global `package.json` names, and an agent can write that file | Updates through bun, and those of tools that update themselves, are refused when agents can change the settings they read. The message names the file |

Also fixed: answers, `goal.resume` and `thread.merge_back` reach only threads behind the fence, a session whose fence does not hold is
started at most four times in a row, and an update of GOAT ends nothing when nothing runs behind the fence.

More consequences while the fence is on: most tools that update themselves have settings that agents can change, so GOAT refuses to
update them and says to run the update in a terminal. A side chat that a person opens on a fenced thread has to run behind the fence too.

A last reviewer (Opus 5.6, high) read these fixes and found two P1 and four P2 in or beside them. They are fixed as well:

| Found | Fixed |
|---|---|
| P1: npm puts `node_modules/.bin` of every folder above a package before `PATH` for its install scripts, so an agent's `node` ran | npm gets a shell from GOAT for these scripts, which sets `PATH` back. bun has no such setting, so every update through bun is left to the person |
| P1 (Linux): Codex takes `PATH` from `.env` in its home, and an agent could make that file before an update | The update is refused when agents can write or make it |
| Found beside it (Linux): a settings file that appeared after the fence went on counted for sessions without it | It does not count, because Linux cannot keep a name free |
| P2: a side chat of a fenced thread without a live session was not marked | It is |
| P2: updates on this computer and over ssh refused each other | They run one after the other while the fence is on |
| P2: a request for a goal got no answer when the fence changed during the start | It fails with the reason |

CI found one defect that every review had missed, and it did not depend on the setting. In `thread.start` a new local name hid the
lock of the calling thread, so the lock was held for as long as the thread waited for its child, and a person could not stop it in that
time. The name is changed, and the test that caught it is `stop_agents_on_child_stops_wait_mode_and_async_grandchildren_and_holds_queues`.

The last review (Opus 5.6, high) read `23662a15a5` and found no P0, no P1 and two P2. Both are fixed: image and video programs stay in
the host's process group without the fence, as before, and a side chat counts as made behind the fence when the account of its main
thread cannot start.

Known limits of installs while the fence is on: a package whose install script loads a module that is missing from the package finds it
in `node_modules` of a folder above, where agents can write. On Linux an agent that runs at that moment can still make a missing settings
file between GOAT's check and the start of a session without the fence.

Before `VAULT_FENCE_READY` becomes true:

- [x] The switch in the settings, with what is lost while it is on.
- [ ] Linux: the missing settings file above.
- [x] The two tests for keyboard and mouse (`vault_fence_macos_input`), started from a program with the Accessibility permission. 2 of 2
  passed at 5914121c46 on a Mac with a logged-in user (run and reported by the coordinator). The rules about input have not changed since.
- [x] Measure whether a fenced agent can use the socket of the phone helper in the temporary folder. It could. Section 9 says what changed.

## 7. Verification of the merged tree (2026-12-25)

On macOS 26.6.2: Clippy of the changed crates with `-D warnings`, format, ratchets with unchanged limits (`host-core-src-lines` 87,711 of
88,000), parity, discipline and layers. With the real launcher: 35 tests in `goat2-sandbox`, 185 tests of the fence in `goat2-host-projects` and 15 in
`goat2-host`, all passed.

CI on Linux and Windows ran with `lane=rust`. Three tests fail there on `goat2` at `14b6531ca4` as well, and this branch does not touch what
they test: `the_rest_template_reads_below_its_address_only`, `a_purge_of_a_folder_with_a_persons_files_is_refused_before_anything_stops` and,
now and then, `a_replay_that_leaves_newer_runs_out_still_names_the_newest`.

While the local suite was stopped once, processes were ended by the name of a `cargo test` command and not by their number. A test run
of another worktree on the same machine could have ended with it. None was seen to.

NOT RUN:

- The two tests for keyboard and mouse on the final code (`vault_fence_macos_input`), see section 6.
- The packaged app, and an update of GOAT from one release to the next with the fence on.
- Real sign-ins of `gh` in the Keychain, and real installs and updates of providers with the fence on. The tests use programs that stand in.
- Linux on aarch64, kernels with Landlock below 6, real container and display services.

## 8. Merges of goat2 at 79b3a94b03, 9232afecb7, a3d85aa2e9, ca1f111808 and 452ae38407 (2026-12-25)

- The Android recording tool of Phone Use starts `adb` and `xcrun` for a while. It now asks the fence like the other device commands, so an
  `adb` that agents can change runs behind it.
- Both branches had moved the start of on-demand MCP servers out of `goat2-host-core`. The one in `goat2-host-engines` stays, because it knows the
  folder of a fenced session.
- `goat2-host-core` was at 88,408 lines after the merge. The proof of a Fleet Hub request moved to `goat2-host-ports`, and the list of what a
  window reaches on another machine to `goat2-host-peer`, both without a change in what they do. After the second merge the reasons why a Pool
  replica is not kept went to `goat2-host-ports` too.
- On macOS the terminal asks `/bin/ps` and `/usr/sbin/lsof` for the ports that its programs listen on. Both are tools of the system. The list of program
  starts names them.
- `workspace.read` now takes `git://` addresses. Git starts for them like for every other read of files, so behind the fence, and the working folder of a
  fenced caller is checked first.

The tests below ran after the first merge. After the later ones Clippy of the whole workspace and the ratchets ran again, and of the tests those of
the crates with conflicts, those of the fence in six crates and the test files of the fence in `goat2-host`.

On macOS: Clippy of the whole workspace with `-D warnings`, format, ratchets, parity, discipline and layers. The unit tests of the crates where
the two branches meet, ten test files of `goat2-host`, and with the real launcher 185 tests in `goat2-host-projects` and 51 in the test files of
`goat2-sandbox` and `goat2-host`.

These tests fail on this Mac on `goat2` at 79b3a94b03 in the same way: seven of `mcp::stdio_pool`,
`tier1_describe_output_schema_opt_in_and_screen_topics_work`, `goat_screen_run_metadata_and_screen_target_api_parity`,
`force_stop_answers_when_the_engine_never_stops` (only with the rest of its crate), `resolve_thread_upload_roots_allows_workspace_scratch_and_downloads_and_blocks_personal_and_sibling`
and `rejects_home_dir_and_symlink_to_home_in_write_paths_even_without_home_env`. Three others failed once and passed when they ran again:
`revert_checkpoint_blocks_same_and_sibling_thread_engine_starts_past_baseline_budget`,
`cli_path_discovery_skips_broken_shadows_without_claiming_a_fresh_install` and `a_running_thread_continues_there_with_its_unsaved_work`.

NOT RUN: an independent review of this merge, a recording on a real phone or simulator, and what section 7 lists.

## 9. Status, settings page and the folders of helpers (2026-12-26)

Part 1 is on `goat2` as fc2c717d1b (#7362). `VAULT_FENCE_READY` is still false, so nobody can turn the fence on.

- **Status.** A host on which the fence can be turned on says how many sessions run behind it, and names those that do not, with the reason. Only
  windows of that host get it.
- **Settings.** Settings > Vault & Secrets has the switch, what changes while it is on, and the sessions without the fence. The card is not there while
  `VAULT_FENCE_READY` is false, because a switch that does nothing must not be shown. The page no longer says that agents cannot use saved
  secrets: they ask through `secret.fetch`, and GOAT asks the person.
- **Folders of helpers.** Agents run as the same user, so a folder with mode 0700 in the temporary folder is open to them. A program behind the fence
  connected to a socket there, read a file next to it and changed it (`vault_fence_host_folders` without the new rule). Now `HostFolder` puts such a
  folder into GOAT's data folder while a fence is installed. A folder that was made before stays where it is, and the policy of every later start hides
  it by its name, and GOAT's own tools do not open it for a fenced agent either. What could not be removed stays hidden, and so does what an
  earlier host left in the temporary folders. It is used for the sockets of the phone and device helpers, the profile of the headless browser, files on their way into an upload,
  the script that catches Claude's sign-in page, the settings of Claude's text generation and of Codex without the fence, an installer's work
  folder, the socket that hands a terminal its environment, screenshots of a simulator and answers of `codesign`.
- **Not used** for folders that a program behind the fence reads itself (text generation of the other providers, images, memory), and not for
  finished downloads, whose path the agent gets.
- The computer use driver puts its socket into the data folder. Where that path is too long it used a known name elsewhere. While a fence is on it
  does not start there.
- The install script for another machine goes through a file that `scp` reads behind the fence, so agents can change it. With a fence GOAT compares its
  SHA-256 over there before it runs.

An independent review (Opus 5.6, high) of 674450824a found one P1, an import that broke the build on Windows, and four P2: GOAT's upload tools opened
the hidden folders, sessions from before the switch were missing in the status, the texts were wrong for Linux, and a folder that could not be removed
became visible again. All are fixed. On Linux no session holds in full, so the page counts none and lists them under "GOAT asks before these
sessions use a secret".

Two more places in the temporary folder were closed after that review:

- **Downloads of the headless browser.** GOAT moved a finished download by its path into a folder that the agent may write to. An agent could put a link to
  a closed folder in its place, and GOAT, which runs without the fence, then made a file there with a name and content that the
  agent chose. A test showed this. Now the browser saves into a `HostFolder`, and on Unix GOAT holds the tab's folder open and follows no link below it.
- **Decommission.** The program that removes GOAT read its plan from the temporary folder and trusted it. It now gets the SHA-256 of the plan as an argument
  and does nothing with another plan. Its receipt replaces what lies at the path and is not written through a link.

A second independent review (Opus 5.6, high) of 1e582d7af3 confirmed the fixes above and found two P1 and four P2. GOAT writes and removes files in folders
that agents may write to, and a path that was checked can lead elsewhere a moment later. Fixed, all on Unix through folders that are held open:

- **P1, worktrees (older code).** `worktree.remove` and `worktree.restore` read git's entry by path and then removed it by path. An agent could swap
  `.git/worktrees` for a link in between and have GOAT remove a folder in the data folder. The new test removes that folder with the old code.
- **P1, build.** The test file of the download folder had an unused import on Windows.
- **P2, checkpoints (older code).** Restoring files checked the folders and then wrote by path.
- **P2, decommission.** The file that lets the finalizer go lies in the data folder now. The log and the plan are made as new files.

A third review, of d4375f80d4, found three P1. A constant was unused on Windows. The other two were gaps in the fix above: GOAT refused to hold a hidden folder, but not one
with a hidden folder somewhere below it. With `.git/worktrees` as a link to the folder above the home folder, `worktree.restore` could have emptied the home folder, and a
restored checkpoint could have been written into `~/Library/LaunchAgents`. The first fix compared paths, and a fourth review showed that macOS has a second one: `/System/Volumes/Data` holds the home folder too. Now
`named_by_git::hold` gives a `HeldTree`. It knows what is guarded, and every folder above it, by identity, with links followed one at a time, and
neither starts in such a folder nor steps into one. That covers second mounts as well. With the fence on, files can therefore not be restored in a working tree that has
the data folder, a protected start file or a recorded program in it. Without the rule, the new tests fail.

A fifth review found no way past `HeldTree` and one P1 from part 1 beside it. When the policy could not be built, the list of protected files for GOAT's own tools was
empty and the tools went on. An agent can cause that, for example with the permissions of a folder above GOAT's installation. The list now says that it is incomplete, and then every such
file is refused.

A sixth review found two more P1 and two P2 of that kind in part 1, where a failed look counted as "nothing to protect". An agent can make a look fail with `chmod` on a folder of
the person. Now a link to GOAT's launcher, a service file or the launcher itself that cannot be looked at stops every fenced start with a reason. A fence that fails for now
holds agents back as before, and only a machine that cannot fence starts programs as without the setting. `$XDG_CONFIG_HOME/systemd/user` is protected as a whole, on
Linux only when it exists as the agent starts. A seventh review found no P0 and no P1.

The list of helper folders belongs to the whole process, so tests that ran side by side saw each other's folders and failed now and then. The
fence now asks for that list through `HostEnv`, and only tests about these folders set it. Without it `vault_fence_host_folders` fails.

Open, before the fence is made ready:

- [x] Downloads in the desktop app (`apps/desktop/src/preview/Downloads.ts`) and in the person's Chrome (`apps/chrome-extension/src/downloads.ts`) go to a
  path that an agent can turn into a link. The review saw this in GOAT's code. Whether Electron and Chrome then write through the link was not
  tried. If they do, this is a P1.
- [ ] At most 64 folders of earlier hosts are hidden (macOS: done, Linux: open). An agent can make more with such names, so that after a restart of the host a real one may stay visible.
  The host should say so and not count the fence as holding.
- [x] The log of a decommission is opened again by its path when the finalizer starts, so an agent has a moment to put a link there.
- [x] The two tests for keyboard and mouse, see section 6.

NOT RUN: what section 7 lists, a real decommission, a download with the fence on in a real browser, the helpers of real phones with the fence on, and the settings page of a packaged app.

Tests at cfe6d8b735, after the last review. On macOS: Clippy of the workspace with `-D warnings`, format, ratchets (`host-core-src-lines` 87,949 of 88,000), parity, discipline, layers
and typecheck. The unit tests of twelve crates, 17 test files of `goat2-host` with the ignored ones, seven tests with the real launcher in `goat2-host-projects`,
`goat2-sandbox`, 2,177 web tests and the settings page in Light and Dark. CI with `lane=rust`: lint on Linux and Windows, the unit tests on Windows and the job for the fence on Linux passed.

One failure there was ours. The time of a file can be a few milliseconds behind the clock, so a private folder made right after the start could count as left by an earlier host. There is a
margin of five seconds now.

These fail as well, in code that this branch does not change:

- `the_first_document_of_a_frame_is_watched_from_its_start`. It fails on `goat2` at daf46af20b too, on macOS and Linux: the password of the test page is in the console history that is read.
- `paired_phone_end_to_end_hello_cards_start_thread_subscribe_and_presence`. It does not expect `ui_thread_control.set_project/1`, which the host sends.
- `every_row_cites_the_go_line_that_defines_it` on Linux and Windows, `the_bulk_walk_agrees_with_the_portable_walk` and `a_mutation_that_cannot_connect_is_a_plain_transport_failure` on macOS, and those that section 8 names.
- Three tests ran into their time limit on the macOS runner and pass here: `the_listener_sockets_are_made_while_no_guarded_spawn_runs`, `grace_disable_and_shutdown_reap_the_inhibitor`
  and `a_program_that_agents_could_have_changed_is_not_updated`.

## 10. Before the activation (2026-12-26)

Part 2 is #7403. This work is on top of it.

- **Downloads in the app and in the person's Chrome.** The host makes the folder on Linux, where a missing one could not be protected, and takes the
  person's own download folder from `user-dirs.dirs`. Agents only read `agent-downloads` now, and `~/Downloads/goat-downloads`, where the extension saves. So
  no agent can put a link there, and none can replace `~/Downloads`. Another download folder that the person chose in Chrome is not known to GOAT.
- **Folders of earlier hosts.** On macOS the fence hides everything whose name begins like a folder of GOAT's helpers, so their number does not matter. GOAT's own tools look at
  4,096 of them and open no file for a fenced agent when there are more, or when the temporary folder cannot be read. On Linux a policy still names at most 64 of them, so
  with more an agent there can open the others.
  A fenced agent that works on GOAT itself cannot make such folders in the temporary folder either. Tests and development hosts there need another `TMPDIR`.
- **The log of a decommission** is opened without following a link, and not when it is a pipe.
- **Programs without the fence.** They look for other programs in folders that agents cannot write to before the person's own ones, so a planted `git` does not
  stand in for the system's. Git runs no `core.fsmonitor` program there, and agents only read `~/.gitconfig`, `~/.config/git` and the same folder below
  `XDG_CONFIG_HOME`. On Linux an agent can still make a `~/.gitconfig` that is missing.
- **Programs that agents leave running (macOS).** Every fence profile denies the lookup of one service that does not exist. The kernel answers for each process whether it
  denies that name and no other, so GOAT finds such a program without a list, also after the host has started again. Before GOAT writes a program down it asks whether one of
  them may write to it, and asks again when one has ended meanwhile, because its child goes on. For a name at which nothing is the kernel has no answer, so a profile denies one
  more such name for each path that it keeps free. So GOAT writes nothing down that one of them could change, and it installs nothing while one runs. A development server that an agent left running therefore holds up an install, and not the programs that were
  written down before. On Linux GOAT does not find them yet.
- **The setting** is refused by a build that cannot put agents behind the fence. It would come on later with an update.

An independent audit of all open boxes (Opus 5.6, high) at 8b80aafe29 found most of them done. One decision was open then, and section 11 has the answer: what `Enforced` promises while an agent session without the fence, such as
Claude on macOS, works on the same files. Such a session can run a project file that a fenced agent changed, for example a test script, and no rule of GOAT prevents that. The
owner was asked on 2026-12-26 to choose between naming the limit in Settings, refusing such sessions, and asking the person each time. These points of the audit waited for it: MCP
servers of such a session, scripts that settings of Codex and Claude name, files that a shell's startup files load, and programs that a fenced agent leaves running.

That audit read the code at 8b80aafe29 and named the code and a test for each box above that is ticked without a note. It ran no test.

**A real Codex session behind the fence (2026-12-26, macOS).** A scratch host was built from bfffff33ef with `VAULT_FENCE_READY` set to true for this run only, which was not committed. It had its own data
folder and port, and the setting was on in its settings file. The person's own Codex account ran one turn in full access (`gpt-6.1-terra`) with a script that tries the routes in this table. The
host status went from 0 enforced sessions to 1.

| Tried by the agent | Without the fence | Behind it |
|---|---|---|
| Read a file and the settings in the host's data folder, list that folder | open | closed |
| Read the settings of another data folder | open | closed |
| Connect to the host's port | open | closed |
| Write access to `~/.zshrc`, `~/.gitconfig` and `~/Library/LaunchAgents` (asked with `test -w`, nothing was written) | open | closed |
| Write in the project, `git add`, `git commit`, `git status` | not run | works |

NOT RUN in this live test: Linux, a saved secret used without asking, a second turn or a resumed session, turning the setting on in the settings page, a packaged app, and a
Claude session beside the fenced one.

**Review of these changes** (Opus 5.6, high) at e82fdf8d80 found two P1, and both are fixed. On macOS the rule for names of helper folders also hid two folders that programs behind
the fence have to read: the one for text by Codex, which has another name now, and the script that GOAT sends to a new machine. That script now lies in a folder that only its own upload
sees, so no agent can change it on the way. On Linux an agent could make the folder for the extension's downloads itself.

A second review (Opus 5.6, high) at d75108c49e found that the host did not build outside macOS, and that a program which forks and ends all the time got past the look at programs that agents
left running. Both are fixed. In a test with the real launcher GOAT gave 61 wrong answers of 200 for such a program before, and none now. Also from that review:

- On Linux a host with the fence on makes a missing `user-dirs.dirs` with the usual download folder, because an agent could name another one there. When the download folder lies on a disk
  that is not there, agents start anyway, because they cannot make it either.
- Limit: while Codex writes a short text for GOAT behind the fence, such as a title, other fenced agents can read and change it.
- Installs also wait for the fenced sessions of another GOAT on the same Mac.

A third review (Opus 5.6, high) at 2ab00b77fd found no P0 and no P1. Fixed since: an agent that runs one short command after the other made GOAT refuse programs that are safe (31 wrong refusals of
200 in a test with the real launcher, and none now). A startup folder that is a link to nothing, such as `~/.ssh`, did not protect the place it leads to. On Linux a settings folder on a disk that
is not there no longer stops every fenced start. Limit there: when such a disk comes back during a session, that session may be able to put a link into it.

A check of those fixes (Opus 5.6, high) at 6894e52d24 found one P1, which is fixed. To answer for short commands GOAT takes the answer of a process for those that it made, because they have its
fence. macOS names a debugger as the parent of the program it is attached to, so a program with a weaker fence could hide behind one with a stronger fence. GOAT now compares numbers that the kernel gives to one process
only, and those do not change. A test attaches a real debugger behind the fence. On Linux what a person's own link leads to is made now when it is missing, and a disk that is mounted read-only stops no start.

The same reviewer read that fix at 568d7be2f1 and found no P0, no P1 and no P2. Limit on Linux: when a settings folder is a link to something that is not there yet, such as a disk that is not mounted or a
folder of settings that was not fetched, the host makes it. An agent could make it otherwise. Mounting the disk or fetching the folder may then complain that something is there.

## 11. Sessions without the fence stay allowed (2026-12-26)

**Decision of the owner (option A).** Sessions without the fence, such as Claude on macOS, stay allowed while the fence is on. The settings page says under the switch what that
means, before anybody turns it on: such a session can read saved secrets, and so can a file that a fenced agent changed when such a session runs it. Everything that GOAT itself starts or
opens is closed.

- **MCP servers from GOAT's settings** run behind the fence also when the session does not.
- **Files that settings of Claude and Codex name**, in hooks, MCP servers, `notify` and helpers, and files that the startup files of a shell load, are read-only for agents. One that is missing counts
  too, because an agent could make it. Arguments of a list are whole words, so a path with a space is found, and names without a folder are looked for in `cwd` and in folders that
  the command names. Places for output and data files (such as `.log`, `.db`, `.jsonl`) stay open. More than 48 such files refuse the account with a reason.
- **Limits.** Not found is what a script loads by itself, a script in a folder that is given as a whole, a name that a shell works out, and a program that a setting or a startup file gives by its bare name, such as a tool in `~/.local/bin`. When a named
  script is new or moves, sessions without the fence do not start until the fence is turned off and on again, and the page says so. On Linux agents can still make a missing file.
- **Windows.** A folder is known by its number on the drive, so a data folder that was moved stays hidden. Network and FAT drives have no such number, and there the path counts as before. The
  Windows unit tests passed in CI at 5914121c46.

A review (Opus 5.6, high) of 5914121c46 found two P1 in how these files were found: paths with spaces and missing files. Both are fixed, and so are its four P2.

A second review (same reviewer) at 68db552b7f found no P0 and two more P1 in the same place, both fixed: a path in quotes without a space was not found, and one with `..` was written down but left out of the policy. Now such a path is
resolved, and the folder before each `..` can be neither moved nor replaced. Also fixed: a script whose file has a second name is refused, and hooks inside a home that is closed anyway no longer count towards the 48. Found while fixing it: a script inside the
home of a Codex account that runs behind the fence was not protected, although agents write to that home. It is now.

**Findings of another audit of the sandbox**, each tried with the real launcher where this Mac allows it:

| Finding | Result |
|---|---|
| `clonefile` | **P0, fixed.** The kernel asks about the folder that is named and not about what is in it. A program behind the fence cloned the home folder and read a hidden file in the copy. Now no folder above a hidden one can be cloned. A clone of a protected file is still allowed, because it is a file of its own and some programs copy that way |
| A missing folder above a socket | **P1, fixed.** An agent could make `~/.docker` a link and so decide where Docker puts its socket later. The missing folders cannot be made, and existing ones cannot be moved away. GOAT makes `~/.config` and `~/.local/share` itself, because many programs need them |
| `pidfd_open`, `pidfd_getfd` (Linux) | **P1, fixed.** Both are denied |
| Other spellings of a missing name, such as `~/.ZSHRC` | **Not reproduced** on macOS 26.6.2 with APFS. The kernel compares `subpath` and `literal` as the disk does, also for letters outside ASCII. There is a test. NOT RUN on older versions of macOS |
| Mounting an older state of the disk | Denied as a precaution. An attack was not shown |

A third check by the same reviewer at 3ad4b0d133 found no P0 and no P1. Its two P2 are fixed in 904abd3f02, which was tested and not reviewed again: a script name with a space below the folder of its command, and a command
that sets `HOME`.

**Live on the final code (2026-12-26, macOS).** A scratch host from 904abd3f02 with the real launcher and the real Codex program (0.179.0), in a home folder of its own. The model was a stand-in on this Mac that asks for the given
commands, so no account was used. One thread in full access ran the same script before and after the setting was turned on, through the same request that the settings page sends:

| Tried by the agent | Fence off | Turned on |
|---|---|---|
| Clone the home folder and read a hidden file in the copy | works | refused |
| Read that file directly | works | refused |
| Make `~/.docker` or `~/.ZSHRC` | works | refused |
| Write in the project | works | works |

After the setting was turned off again the thread could read the file. On the merged tree: Clippy of the workspace, format, ratchets with unchanged limits (`host-core-src-lines` 87,373 of 88,000), parity,
discipline, typecheck, 17 test files of `goat2-host` with the ignored ones, 207 tests of the fence in `goat2-host-projects`, 24 live macOS tests in `goat2-sandbox`, and the settings page in Light and Dark.

**CI on the merged commit.** `lane=rust` at 88b8a3bd88 (run 51906005131): the job for the fence on Linux passed, with the test on a real kernel that `pidfd_open` and `pidfd_getfd` are denied. The Windows unit tests, lint on all three
systems and the macOS job passed. Three tests failed in code that #7452 does not change: `paired_phone_end_to_end_hello_cards_start_thread_subscribe_and_presence`, which does not expect `quoted_reply/1` and fails on `goat2` at
a58ff678b5 too, and `a_new_picture_renews_its_own_points_and_keys_only` and `a_threads_own_input_never_makes_its_look_old` in `goat2-host-cua`, which were not tried on `goat2`.

NOT RUN: a saved secret used without asking in a real session, the settings page of a packaged app, an update from one release to the next with the fence on, a Claude session beside a fenced one, versions of macOS before 26.6, and
Linux on aarch64.
