# Full uninstall and the container keepalive (decommission race)

## Goal
- A decommissioned machine without a systemd user manager stops for good: its keepalive loop ends before its host does,
  and nothing starts the host again 30 seconds later or at the next boot hook.
- `goat2 uninstall [--dry-run] [--yes] [--purge-data] [--json]` removes one data folder's GOAT 2 server from a machine,
  shows every item first, keeps the data folder unless `--purge-data` is passed, and leaves alone (and names) whatever
  another data folder, channel or program owns.

## Baseline & Audit Evidence
Baseline `b27963d2f4` (origin/goat2, 2026-12-24). Work class C4 (deletes user data on request, new CLI contract).
- Inferred: `scripts/install-goat2-server.sh` `start_keepalive` writes `<prefix>/keepalive.sh` and starts it with setsid.
  The loop holds `<prefix>/keepalive.lock` (flock, fd 9), writes its pid to `<prefix>/keepalive.pid` and every 30 s runs
  `goat2-host serve --data-dir <data>` (its own session) when `goat2-host status` fails. Its TERM trap removes the pid file.
- Inferred: `crates/goat2-host-service/src/decommission.rs:66-82` uninstalls the service, else asks the host to stop. It
  never looks at the loop, so the loop starts the host again. A `serve` the loop started just before has no
  `host.json` and no store lock yet, so stopping only the loop still leaves a window.
- Observed: on a live container the loop is `dash` with exactly two arguments, the second `keepalive.sh`; fd 9 is the lock.
- Inferred: `goat2-host stop`, `service uninstall`, `collect_garbage` (update/activation.rs), `execute_wipe`
  (goat2-fleet) and `chrome_bridge::installer` already hold most ownership rules. No command joins them.
- Inferred: `uninstall_owned` (chrome_bridge/installer.rs) deletes a manifest it cannot parse, and has no preview.
- Inferred: one prefix (`~/.local/share/goat2-host`) can serve several data folders (one service per data folder, shared
  `versions/` and launchers). Channels differ by data folder: `.goat2`, `.goat2-release`, `.goat2-dev`.
- Inferred: `goat2-pen join/up` may register an OS service (`goat2-pen.service`, `si.goat.goat2.pen`) that starts
  `<prefix>/versions/<v>/goat2-pen`; removing versions under it would leave a crash loop.

## Decisions
### A. Keepalive (`goat2-host-service/src/keepalive.rs`, Linux; other systems have none)
1. `stop(prefix, data_dir)`: read `keepalive.sh` (regular file, owned by this user, the installer's header line, and its
   `data='...'` line unquoted). Another data folder's loop is reported as foreign and left running.
2. Take `keepalive.install.lock` (what the installer holds while it starts a loop), read the script again, then try
   `keepalive.lock`. Free: no loop runs. Held: a loop runs and its pid must be proven.
3. Proof before any signal, all required: pid from `keepalive.pid`; a pidfd opened first (so the pid cannot be reused);
   the process belongs to this user; its command line is exactly `<shell> <that keepalive.sh>` (same device and inode); it
   has `keepalive.lock` open (same device and inode). Any miss: nothing is signalled, the caller gets an error.
4. SIGTERM through the pidfd (without pidfd support: identity read again right before `kill`), wait for the lock. After
   15 s prove again and SIGKILL. Taking the lock is the proof that the loop ended.
5. While holding both locks, delete `keepalive.sh` and `keepalive.pid` (the equivalent of removing a systemd unit: a boot
   hook that runs the script finds nothing).
6. Settle a host the loop had just started: until no process of this user has the argv the loop uses
   (`[setsid] <host> serve --data-dir <data>`), keep asking the host to stop; at most 90 s, then an error.
- `SystemEffects::uninstall_host` runs this for each candidate prefix (the running binary's prefix, then the default)
  before the service uninstall and the host stop. An unproven loop fails the step: the finalizer then keeps the data
  folder and reports why (its existing rule).

### B. `goat2 uninstall`
- `goat2-host-service/src/uninstall.rs` builds one `Plan` (items to remove, skipped with owner and reason, kept,
  blockers) without writing anything, and applies it. Preview and removal use the same plan; each path's ownership is
  checked again right before it is removed.
- Order: update lock, keepalive, service, host stop, Pen service, Chrome bridge, launchers, versions and install files, data.
  If the keepalive, service or host cannot be stopped nothing after it runs.
- Shared prefix: when another data folder still uses it (another GOAT service definition that names the prefix or its
  launchers, a keepalive for another folder, another `current/<unit>`, a live host of another folder), launchers and
  versions all stay and the report names who uses them. Definitions that cannot be read count as a user. Before versions
  go, running processes from the prefix are looked for again (Linux).
- Only names GOAT creates are removed in the prefix (version folders holding `goat2-host`, staging folders, known files);
  the prefix folder itself is removed only when empty. Launchers must resolve into `<prefix>/versions` (Windows: the
  installer shim's first line). A desktop app's links are skipped.
- Chrome bridge: both channels; a manifest goes only when it parses and names this data folder's wrapper.
- Pen 2: a Pen service definition of this data folder that starts a program from this prefix is disabled and removed;
  a node still running from the prefix is asked to stop over its control socket. Mesh membership is not changed (the
  node's files are in the data folder) and no `down` marker is written, so a reinstall comes back.
- Data: kept by default. `--purge-data` needs a folder that passes `check_wipe_path` and holds GOAT's own files, is not
  used by a live app host, and is removed under the store lock with the finalizer's code. The preview says managed
  worktrees go with it.
- Without `--yes` or `--dry-run`: the preview and exit 2, like `storage reclaim`. Both together: refused.
- Blockers stop a real run before any change and show in the preview: the desktop app runs this host; the command runs
  inside the host it would stop (a GOAT thread's shell); a keepalive that cannot be proven.
- Exit codes: 0 done (skipped items are not failures), 1 something failed or a blocker, 2 needs `--yes`.

### C. Not changed
`scripts/release/windows-nsis-script.ts`, `install_recipes.rs`, `goat2-host-core`. The desktop app has its own uninstaller.
Windows cannot delete the running executable: that version is reported as left, with its path.

## Tests (red first)
- Service crate, Linux: the installer's real loop text (read from `install-goat2-server.sh`) with a stub host: stopped and
  does not come back; pid file naming an unrelated process, missing pid file, foreign data folder: nothing signalled;
  a `serve` in flight is waited for.
- `goat2-host` integration, Linux: real binaries in a scratch home and prefix, a 1 s loop, `decommission-finalize`: host and
  loop gone and still gone after several intervals (fails on the baseline); `goat2 uninstall` dry run changes nothing,
  real run removes, data kept; purge; second data folder keeps versions.
- Uninstall plan units: ownership of launchers, versions, shared prefix, unsafe purge paths, blockers.
- Chrome bridge: foreign and unreadable manifests stay. CLI parser and output.

## Changes after the plan audit and the code review (these win over the sections above)
- The update lock is held from before the loop stops until the data step ends, so an update cannot start a host meanwhile.
- A service error fails the retire step while a service of this data folder is registered. Without a user manager its
  unit file is removed directly.
- A service is found by the data folder it records, however that folder was typed at its install (trailing slash, link),
  and is uninstalled with that spelling. A host that is still the main process of a systemd unit fails the step.
- The first shipped loop has no trap and its `sleep` keeps the lock: 45 s are allowed for the lock once the loop ended.
- The prefix that `~/.local/bin/goat2-host` leads to is searched for a loop as well.
- `--purge-data` refuses a folder with entries GOAT does not create, keeps `workspace-leases` and `update-locks` while
  another server uses them, and does not run when the Pen 2 node could not be stopped.
- Stopping the Pen 2 node leaves no `down` marker, unless one was there before.
- Windows: this account's Pen logon task is previewed, ended and deleted; other tasks count as users only when their
  definition starts this install; processes are listed with ToolHelp; the service step runs in the sibling `goat2-host`.
- Round 2 of the code review: Windows task definitions are compared without the `\\?\` prefix and in any case; the Windows
  service is looked up by reading Task Scheduler, which writes nothing; a purge takes Pen's own `daemon.lock`, so a node
  that this uninstall does not stop refuses it, whichever install started it; after a service uninstall the definitions
  are read again; a systemd older than 240 no longer blocks a retire step.
- Chrome on Windows: ownership is decided once per manifest file, then the registry keys go, then the file.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/08f909c5 | uninstall lane | this entry | `011aa3b947`, review fixes `ad645d3e99` and `750069769b`, `goat2` merged in at `75f4fe82cd` (2026-12-24) |

## Verification Proofs
On Linux x86_64, at `75f4fe82cd` (`goat2` `0c1534da02` merged in):
- `cargo test -p goat2-host-service -p goat2-host-cli`: 844 and 163 passed, 0 failed, 1 ignored.
- `cargo test -p goat2-host-screen --lib chrome_bridge`: 23 passed.
- `cargo test -p goat2-host --test uninstall_keepalive` (real binaries, the installer's real loop): 6 passed.
- 50 runs of the real-binary "never comes back" test and the keepalive tests on `750069769b`, with four busy loops on four
  cores: 50 passed.
- Red first: without the keepalive step and the wait for a starting host, both "never comes back" tests fail.
- `cargo clippy -p goat2-host-service -p goat2-host-cli -p goat2-host-screen --all-targets -- -D warnings`: exit 0.
- `cargo fmt --all -- --check`, layers, discipline, surface parity, client parity pairs: exit 0.
- Ratchets: exit 0 on `750069769b`. At `75f4fe82cd` only `host-core-src-lines` fails (88049 / 88000). It comes with `goat2`
  `0c1534da02`: this branch changes nothing in `crates/goat2-host-core`.
- `cargo check --target x86_64-pc-windows-msvc` for the three crates: exit 0, with C dependencies replaced by an empty
  compiler. It proves that the Rust code type-checks and nothing about linking or behavior.
- Plan audit: 8 P1, all answered above. Code review of `011aa3b947`: 5 P1. Code review of `ad645d3e99`: 4 P1. All answered above.
- Code review of `750069769b`: PASS, 0 P0 and 0 P1. The merge of `goat2` after it had three conflicts between adjacent
  additions; both sides were kept.

## Open Gaps
- NOT RUN: any run on Windows or macOS, and any build for macOS.
- NOT RUN: a retire step against a live systemd user manager with a second spelling of the data folder. The lookup by
  spelling has unit tests.
- `direct_cdp::ops_wait::function::tests::a_function_wait_is_read_only_bounded_and_masked` (goat2-host-screen) fails on
  the baseline as well on the machine used here.
- A host that runs in a systemd unit whose manager does not answer is not reported as such (`systemd_unit_of`).
- Windows cannot delete the running executable: its version folder is reported and stays.
- With a user manager older than systemd 240, uninstall keeps the launchers, the versions and an installed Pen service,
  because their users cannot be read. The host itself is retired.
- On Windows, a second `--purge-data` run after the data folder is gone creates the folder again, with a lock file, and exits 1.
- `goat2 host restart` does not know about a retire step. One that a person runs at the same moment can start a host again.
