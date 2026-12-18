# Windows idle spawn audit

## Goal

A GOAT 2 host on Windows that is not doing anything for the person should start as few child
processes as it can, open no console window, leak no handles and run no Windows-only polling loops.
This entry records an audit of the Windows paths in `crates/` (host, engines, workspace, platform)
and `apps/desktop/`, the measurements it started from, and the fix that came out of it.

## Baseline & Audit Evidence

Baseline: `goat2` at `79c6a83e`. Machine: Windows 11 Pro build 26300, Git for Windows 2.55.0, the
nightly GOAT 2 host of 2026-12-18 running as the scheduled background host.

### Observed on the live host (one machine, one window each)

- Process starts: a WMI process-creation subscription (`__InstanceCreationEvent WITHIN 0.1` on
  `Win32_Process`) logged new processes with their parent for six minutes while the host served one
  thread. The host started 27 children: `git rev-parse --verify HEAD` (with an `@{upstream}` sibling
  whose command line exited before WMI could read it) in pairs every two minutes, provider
  `--version` probes, fleet updater probes and one memory embed worker. 28 `conhost.exe` processes had
  one of those children as parent. WMI polls every 100 ms, so processes shorter than that can be
  missed: these counts are a lower bound.
- Each host `git` call started `git.exe` from Git for Windows' `cmd` folder, which started a second
  `git.exe`: one logical git call was three processes (launcher, git, console host).
- Handles and CPU: `Get-Process` sampled every 10 s for 5 min. The host held 458 to 474 handles and 42
  to 45 threads with no upward trend. No handle leak showed in that window; a longer run was not made.

### Inferred from reading code at `79c6a83e`

1. Console flags. Every production `creation_flags` call keeps `CREATE_NO_WINDOW`, and the
   `windows-visible-child` ratchet (`scripts/lib/ratchet-windows-spawns.ts`, budget 0 in
   `scripts/ratchets.json`) covers `Command::new` sites and `child_process` calls in `apps/desktop`.
   No missing flag was found. The hidden console host per child follows from `CREATE_NO_WINDOW` in a
   host that has no console of its own (2026-12-07-windows-background-consoles.md); visible windows
   were not enumerated in this audit.
2. Windows helper programs. Every `icacls`, `tasklist`, `taskkill` and `whoami` call found by name in
   `crates/` sits in a test module. `powershell.exe` and `schtasks.exe` run in production from the Windows
   service commands (`goat2-host-service/src/service/windows/` and its siblings: install, status,
   update) and the provider install recipes; whether anything runs those on a schedule was not traced
   in code, and the idle process log showed no `powershell.exe` started by the host. A search by
   program name misses programs named through variables. PATH lookups read the
   file system directly (`goat2-engine-api/src/windows_shim.rs`, `goat2-engine-codex/src/windows_program.rs`);
   nothing runs `where.exe`. The `schtasks /Query` in `goat2-host-mesh/src/pen_node_switch.rs` runs only
   with `GOAT_PEN_IMPL=rust`. The Windows metered-network probe (`netsh`,
   `goat2-host-memory/src/memory/model_manager/metered.rs`) runs only before a model download. The
   desktop notification status (`powershell.exe`, `apps/desktop/src/notifications/desktopNotificationStatus.ts`)
   runs only when Settings › Notifications asks.
3. Timers and loops. `apps/desktop` has three intervals: the low-memory watchdog (60 s, `unref`), the
   running-work poll (armed only while an install waits) and a macOS-only permission check. The
   short sleeps found in Windows-compiled Rust are bounded stop-time waits or Unix-only code.
4. The hot path. `goat2-host-core/src/core/pr_sync.rs` sweeps every 60 s and, for each repository group
   its policy picks, calls `ForgeHost::discovery_revision` (`goat2-host-forge/src/forge/host/discovery.rs`),
   which ran `git rev-parse --verify HEAD` and `git rev-parse --verify @{upstream}` every time, also
   when nothing in the repository had changed. These match the pairs in the process log.

## Decision

git stays the source of the probe's answers, within the known limits below. Before git runs,
`forge/host/revision_probe.rs` hashes the contents of the files both answers are read from: the `.git`
folder or `gitdir:` file, `commondir`, `HEAD`, `packed-refs`, every loose ref under the repository's
`refs` (and a linked worktree's own `refs`), and the config files (`forge/host/revision_config.rs`): the
repository's `config` and `config.worktree`, the global files (or the absolute `GIT_CONFIG_GLOBAL`), and
the system files (`GIT_CONFIG_SYSTEM`, `/etc/gitconfig`, `%PROGRAMDATA%\Git\config` and the one under the
install prefix of the git on PATH). Config files are hashed as bytes and never parsed. After git
answers the hash is taken again, and the answer is kept only when both are equal. A kept answer is
returned without a process while the hash stays the same, for at most 10 minutes. Contents are hashed,
never timestamps, because a moved loose ref keeps its length and FAT or HFS+ clocks are coarse.

The hash gives up, and git runs as before, for reftable repositories, an `include`/`includeIf` section or
`refStorage` in the repository config, environment variables that move the repository, its config or
its refs (a relative `GIT_CONFIG_GLOBAL` or `GIT_CONFIG_SYSTEM` included), a `.git` without a valid `HEAD`,
`objects` and `refs`, HEAD or a loose ref naming something outside `refs/`, a link or special file
inside the repository files it reads (config files may be links to regular files), more than 4096
directory entries under `refs`, or more than 8 MiB read. The folder is resolved to its physical path
first, as git does. For `@{upstream}`, git runs with `LC_ALL=C`, and only its fatal exit with one of its
"no upstream" messages (none configured, not stored as a remote-tracking branch, a missing ref, no
branch) is kept as "no upstream"; a timeout, a failed start or any other failure is never kept. The
cache holds 256 folders and forgets the least recently used first. File reads run through
`goat2_engine_api::fs_gate::probe`, so a stuck folder cannot park a runtime worker.

Known limits, each bounded by the 10 minute expiry: files a global or system config includes are not
hashed, nor a system config compiled into a place not listed above; a ref that moves and moves back
entirely while one git run reads (between the two hashes) can leave that run's answer kept.

Not changed, recorded for later work:

- One hidden `conhost.exe` per console child is the cost of `CREATE_NO_WINDOW` for a host without a
  console. Spawning less is the lever this change uses.
- Calling Git for Windows' `mingw64\bin\git.exe` directly would save the launcher process on every git
  call, but the launcher also sets PATH and other variables that hooks and helpers rely on.
- Provider `--version` and fleet updater probes came in bursts 11 s to 80 s apart. The fleet probe
  cache keeps results for 60 s after last use (`goat2-host-service/src/service/fleet_updater.rs`
  `PROBE_CACHE_TTL`); what triggered each burst was not traced.

## Review

- Round 1 on `9d1ef327` (P0 0, P1 6, P2 2): refs outside `refs/heads` and `refs/remotes`, an incomplete
  nested `.git` and links in the folder path, global, system and included config, transient non-zero
  exits kept as "no upstream", a ref moving and coming back while git read, unbounded or link-following
  directory reads; LRU ties and devlog wording. Addressed in `a1fb4e10`.
- Round 2 on `a1fb4e10` (P0 0, P1 5, P2 3): gaps in the include parser (byte order mark, escapes,
  quoting), `GIT_CONFIG_NOSYSTEM` values and relative overrides, include targets on unreachable shares,
  exit 128 being git's generic fatal status, a loose symbolic ref pointing outside `refs/`; the
  between-hashes race, an `Instant` subtraction in a test helper, devlog wording. Addressed by dropping
  the parser (config hashed as bytes, repository includes give up), classifying "no upstream" by
  message under `LC_ALL=C`, checking every loose ref, and expiring entries by deadline; the race is the
  known limit above.

## Verification (Windows 11, native)

- Fail first, first round: with only the `discovery.rs` change stashed,
  `cargo test -p goat2-host-forge --lib revision_probe` failed 3 of 5: an unchanged repository started
  8 gits for 4 reads (expected 2), a linked worktree 4 (expected 2), a branch without upstream 14
  (expected 12).
- Fail first, review round 1: with the ref walk narrowed back to `refs/heads` and `refs/remotes`,
  `an_upstream_outside_refs_remotes_is_followed` returned the old upstream.
- Branch tip (with `CARGO_BUILD_JOBS=2`): `cargo test -p goat2-host-forge --lib revision_probe -- --test-threads=2`
  9 passed, 0 failed; `cargo test -p goat2-host-forge --lib discovery -- --test-threads=2` 6 passed;
  `cargo clippy -p goat2-host-forge --all-targets -- -D warnings` exit 0; `cargo fmt --check -p goat2-host-forge`
  exit 0; `node scripts/check-discipline.ts origin/goat2` 0 findings; `git diff --check` clean.
- Whole `goat2-host-forge` lib suite, default threads: 821 passed, 3 failed on `9d1ef327`; 824 passed, 4
  failed on `a1fb4e10`. `cursor_origin::provider::tests::provider_declares_v1_members_and_viewer_refusal`
  fails the same way on the baseline `79c6a83e` on this machine. The others
  (`git_status_local_never_blocks_on_slow_pr_driver…`, `orphaned_branch_configuration_is_a_collision…`, two
  `vcs_broadcaster::degraded_tests`) passed when run alone; the first run hit git calls over 30 s
  under full parallel load.
- `cargo check -p goat2-host-core --all-targets` (the caller in `pr_sync.rs`) exit 0 on `9d1ef327`; the
  method's signature did not change after it.

NOT RUN: the whole `goat2-host-forge` lib suite on the branch tip and `cargo check -p goat2-host-core` on
the tip (the machine was asked to keep cargo load low; focused tests above ran instead).
NOT RUN: `python3 scripts/check-layers.py` (no Python on this machine) and `pnpm check:ratchets` (no pnpm
or `node_modules` here). The only manifest change turns on `test-support` for the existing
`goat2-host-worktree` edge in dev-dependencies, and no production `Command::new` was added.
NOT RUN: a repeat of the idle process trace against a host built from this branch.
