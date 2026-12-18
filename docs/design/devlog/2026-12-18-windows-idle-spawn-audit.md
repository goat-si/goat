# Windows idle spawn audit

## Goal

A GOAT 2 host on Windows that is not doing anything for the person should start as few child
processes as it can, open no console window, leak no handles and run no Windows-only polling loops.
This entry records an audit of the Windows paths in `crates/` (host, engines, workspace, platform)
and `apps/desktop/`, the measurements it started from, and the fix that came out of it.

## Baseline & Audit Evidence

Baseline: `goat2` at `79c6a83e`. Machine: Windows 11 Pro build 26300, Git for Windows 2.55.0, the
nightly GOAT 2 host from 2026-12-18 running as the scheduled background host.

### Observed (measured on the live host)

- Process starts: a WMI process-creation subscription (`__InstanceCreationEvent WITHIN 0.1` on
  `Win32_Process`) logged every new process with its parent for six minutes while the host served one
  thread. The host started 27 children: `git rev-parse --verify HEAD` and its `@{upstream}` sibling in
  pairs every two minutes, provider `--version` probes, fleet updater probes and one memory embed worker.
  Each of the 27 had its own `conhost.exe` (28 counted): every console child started with
  `CREATE_NO_WINDOW` gets a hidden console of its own, since the host itself runs without one
  (2026-12-07-windows-background-consoles.md). No visible window was involved.
- Each host `git` call resolves to Git for Windows' `cmd\git.exe` launcher, which starts the real
  `git.exe`: one logical git call is three processes (launcher, git, console host).
- Handles and CPU: `Get-Process` sampled every 10 s for 5 min. The host held 458 to 474 handles and 42 to
  45 threads with no upward trend: no handle leak in that window.

### Inferred from reading code at `79c6a83e`

1. Console flags. Every production `creation_flags` call keeps `CREATE_NO_WINDOW`, and the
   `windows-visible-child` ratchet (`scripts/lib/ratchet-windows-spawns.ts`, budget 0 in
   `scripts/ratchets.json`) covers `Command::new` sites and `child_process` calls in `apps/desktop`.
   No missing flag was found.
2. Windows helper programs. Every `icacls`, `tasklist`, `taskkill`, `whoami` and `powershell` call found in
   `crates/` outside service install and update paths sits in a test module. PATH lookups read the
   file system directly (`goat2-engine-api/src/windows_shim.rs`, `goat2-engine-codex/src/windows_program.rs`);
   nothing runs `where.exe`. The `schtasks /Query` in `goat2-host-mesh/src/pen_node_switch.rs` runs only
   with `GOAT_PEN_IMPL=rust`. The Windows metered-network probe (`netsh`,
   `goat2-host-memory/src/memory/model_manager/metered.rs`) runs only before a model download. The
   desktop notification status (`powershell.exe`, `apps/desktop/src/notifications/desktopNotificationStatus.ts`)
   runs only when Settings › Notifications asks.
3. Timers and loops. `apps/desktop` has three intervals: the low-memory watchdog (60 s, `unref`), the
   running-work poll (armed only while an install waits) and a macOS-only permission check. The
   short sleeps in Windows-compiled Rust are bounded stop-time waits or Unix-only code.
4. The hot path. `goat2-host-core/src/core/pr_sync.rs` sweeps every 60 s and, for each repository group
   its policy picks, calls `ForgeHost::discovery_revision` (`goat2-host-forge/src/forge/host/discovery.rs`),
   which ran `git rev-parse --verify HEAD` and `git rev-parse --verify @{upstream}` every time, also
   when nothing in the repository had changed. These are the pairs the process log shows.

## Decision

The probe keeps its answers exact, and git stays the source of them. Before git runs,
`forge/host/revision_probe.rs` hashes the contents of every file both answers are read from (the
`.git` folder or `gitdir:` file, `commondir`, `HEAD`, `config`, `config.worktree`, `packed-refs` and every
loose ref under `refs/heads` and `refs/remotes`). When the hash equals the one taken before the last
answer, that answer is returned and no process starts. Contents are hashed, never timestamps, because
a moved loose ref keeps its length and FAT or HFS+ clocks are coarse. The hash gives up, and git runs as
before, for reftable repositories, an `include` or `refStorage` in the repository config, environment
variables that move the repository, its config or its refs, a `.git` that is not a repository, more
than 4096 loose refs or more than 8 MiB read. A missing upstream (git exits non-zero) is kept as an
answer; a timeout or failed start is never kept. The cache holds 256 folders and forgets the least
recently used first. The file reads run through `goat2_engine_api::fs_gate::probe`, so a stuck folder
cannot park a runtime worker.

Config outside the repository (global or system) is not hashed: a branch's upstream lives in the
repository's own config.

Not changed, recorded for later work:

- One hidden `conhost.exe` per console child is the cost of `CREATE_NO_WINDOW` for a host without a
  console. Spawning less is the lever this change uses.
- Calling Git for Windows' `mingw64\bin\git.exe` directly would save the launcher process on every git
  call, but the launcher also sets PATH and other variables hooks and helpers rely on.
- Provider `--version` and fleet updater probes came in bursts 11 s to 80 s apart. The fleet probe
  cache keeps results for 60 s after last use (`goat2-host-service/src/service/fleet_updater.rs`
  `PROBE_CACHE_TTL`); what triggered each burst was not traced.

## Verification (Windows 11, native)

- Fail first: with only the `discovery.rs` change stashed, `cargo test -p goat2-host-forge --lib revision_probe`
  failed 3 of 5: an unchanged repository started 8 gits for 4 reads (expected 2), a linked worktree 4
  (expected 2), a branch without upstream 14 (expected 12). With the change: 5 passed, 0 failed.
