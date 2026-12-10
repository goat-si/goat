# ademark: clean-machine cold-start bench

ademark captures one JSON run per (commit, machine) and compares a before commit with an after commit on the
same machine. Part 4 Wave 1 slices attach the diff to their pull request, so every startup or memory claim has a
measured before/after pair behind it.

| file | what it does |
|---|---|
| `schema.ts` | the run format (`schemaVersion: 1`), the metric list with units, gates and budgets, and a strict parser |
| `diff.ts` | compares two runs: Markdown table on stdout, optional JSON report, exit 1 on a breach, 2 on bad input |
| `run.ts` | `--mode preflight` (is this machine clean?), `--mode host-boot` (times goat2-host cold boot), `--mode diff` |
| `footprint.ts` | the RSS and child count of the host's process tree, from `ps -A -o pid=,ppid=,rss=` (numbers only) |
| `fake-host.ts` | a stand-in goat2-host for `host-boot --dry-run` and the tests: start line, `/health`, one helper, stdin stop |

No dependencies beyond Node (the repository's Node runs the `.ts` files directly). Tests:
`node --test scripts/bench/ademark/*.test.ts`. CI runs them in Repo Hygiene, including a real `host-boot`
against `fake-host.ts` that checks neither the host nor its helper outlives the run.

## Metrics and gates

Values are medians of their samples. Only the gated rows can fail a diff; the others are reported so a reviewer
sees them move.

| metric | unit | fails when |
|---|---|---|
| `A1_cold_start_s` | s | after > before + 5% |
| `A2_relaunch_s` | s | report only |
| `A4_first_word_ms` | ms | report only |
| `A5_at_rest_mb` | MB | after > before + 30 MB |
| `A6_idle_cpu_pct` | percent of one core | after > before + 0.15 percentage points |
| `A7_under_load_mb` | MB | report only |
| `A8_typing_lag_p95_ms` | ms | report only |
| `A9_ghost_weight_mb` | MB | after > 0 |
| `A10_per_thread_mb` | MB | report only |
| `A11_long_thread_ms` | ms | report only |
| `B1_hello_tokens` | tokens | report only |
| `B1_sidecall_tokens` | tokens | after > 0 |
| `GPU_iosurface_regions` | count | report only |
| `H1_host_announce_ms` | ms | report only (`run.ts --mode host-boot`) |
| `H2_host_ready_ms` | ms | report only (`run.ts --mode host-boot`) |
| `H3_host_rss_mb` | MB | report only (`run.ts --mode host-boot`) |
| `H4_host_children` | count | report only (`run.ts --mode host-boot`) |

A gated metric measured before but missing after fails as `missing`: the diff cannot show it did not regress.
`diff.ts` refuses runs from two different machines (OS, CPU model, core count, memory) unless
`--allow-cross-machine` is passed, and warns when either run is not official.

`run.ts` measures H1 to H4 itself. H3 and H4 are read once `/health` answers and `--settle-ms` (default 1000) has
passed: the resident memory of goat2-host plus every process under it, and how many processes run under it. They
are recorded only when every sample has them, and a host that exits while they are read, or a process table that
cannot be read, fails the sample. macOS and Linux read `ps`; Windows reads `Win32_Process` through a hidden
Windows PowerShell 5.1 (pid, parent pid, working set, creation time, numbers only) and counts the working set as
RSS. On Windows the console host (`conhost.exe`) that the system attaches to every windowless console process is
left out of both, so the numbers stay comparable with macOS and Linux, and a process whose recorded parent pid
started after it (a reused pid) is not counted as that parent's child. `--merge` replaces H1 to H4 as one set. The A,
B and GPU metrics come from the Wave 1 measurement slices. Until a slice
has its own measuring tool, it writes its median values into the run file with the same schema (`--merge` keeps
the host-boot metrics already there), and the parser refuses a value that is not the median of the samples given.

## Clean-machine checklist (official runs)

A run is official only when every item holds. Run the before and after commits back to back in one session on
the same machine.

1. **Dedicated user.** A local account used only for benchmarking: no login items, no menu bar apps, no other
   GOAT data dir. Log in fresh (reboot, then log in to this account only).
2. **Reboot first.** It clears swap, and preflight requires 0 MB of swap in use.
3. **60 Hz display.** On a ProMotion or high refresh display, set the refresh rate to 60 Hz (System Settings,
   Displays) so frame-paced numbers (A8, A11) compare across machines.
4. **Spotlight off.** `sudo mdutil -a -i off` for the session (`sudo mdutil -a -i on` afterwards). On Linux, stop
   desktop indexers (for example `tracker-miner-fs`, `baloo`).
5. **iCloud and sync off.** Sign out of iCloud Drive or pause it; quit Dropbox, Google Drive and other sync clients.
6. **Automatic updates off.** macOS Software Update and App Store automatic downloads, Homebrew auto update
   (`HOMEBREW_NO_AUTO_UPDATE=1`), Linux unattended upgrades and package timers; Time Machine and other backups paused.
7. **Power.** On AC power, Low Power Mode off, display and system sleep off for the session.
8. **Drop file caches before every cold sample (A1, H1, H2).** macOS: `sudo purge`. Linux:
   `sync && echo 3 | sudo tee /proc/sys/vm/drop_caches`. `host-boot --drop-caches` does this before each sample
   through `sudo -n`, so give the bench user passwordless sudo for exactly that command; `--official` requires it.
9. **Quiet CPU.** Background CPU must stay below 0.1 core: `node scripts/bench/ademark/run.ts --mode preflight`
   samples it over 5 s, together with swap, leftover `goat2-host` processes and free disk (>= 40 GB).
10. **No debugger.** Never start the app with `--remote-debugging-port`, `--inspect` or an inspector build
    (`GOAT2_DEV_INSPECT=1`) for an official A1 run: attaching costs startup time. Use them only for unofficial runs.
11. **Same build kind.** Before and after are the same channel and build profile (both release builds).

## Workflow

```sh
# 1. Is this machine clean? (exit 0 ready, 1 not ready; JSON report on stdout or --json)
node scripts/bench/ademark/run.ts --mode preflight

# 2. Before commit: time goat2-host cold boot (caches dropped and a fresh scratch data dir and HOME every run,
#    no inherited GOAT2_* variables; --official reruns the preflight and refuses on a dirty machine).
node scripts/bench/ademark/run.ts --mode host-boot --official --drop-caches --runs 7 \
  --host-binary <before-build>/goat2-host --sha <before-sha> --out before.json

# 3. Same for the after commit.
node scripts/bench/ademark/run.ts --mode host-boot --official --drop-caches --runs 7 \
  --host-binary <after-build>/goat2-host --sha <after-sha> --out after.json

# 4. Compare: Markdown on stdout (paste it into the pull request), exit 1 on a breach.
node scripts/bench/ademark/run.ts --mode diff --before before.json --after after.json --json diff.json
```

To check the harness itself without a goat2-host build, boot the stand-in host:

```sh
node scripts/bench/ademark/run.ts --mode host-boot --dry-run --runs 3
```

A dry run records the all-zero commit and `official: false`, and refuses `--official`, `--merge`, `--drop-caches`,
`--sha`, `--host-binary` and `--engine`: its numbers describe `fake-host.ts`, never GOAT.
`diff` refuses a dry run next to a real run, and compares two dry runs only with `--allow-dry-run` (a harness check).

H3 and H4 joined schema version 1 after it first shipped. Readers from before them refuse files that carry them, so
run `diff` with the harness of the newest checkout (it reads files with or without them).

`host-boot` starts the host the way the desktop app does (`apps/desktop/src/main.ts`, `hostSupervisor.ts`): an
app-owned host with `GOAT2_SHELL_ENV=desktop` (no login-shell probe). It waits for the JSON start line on stdout
(H1), then for the first `/health` 200 on the announced port (H2), then stops the host by closing its stdin, as when
the app quits, and kills its process group if it is still there after 15 s. `--official` defaults to
`--engine fake`, which keeps a Codex install (or its absence) out of the numbers; `--engine codex` overrides it.
To measure a remote machine, copy this folder and the host build there
and run the same commands on it: runs record no host name or user name, only OS, architecture, CPU and memory.
