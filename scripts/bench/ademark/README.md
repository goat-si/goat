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

## Schema v2 and app mode (Part 14)

Release builds ship Electron Fuses 7/7 with `EnableNodeCliInspectArguments` off, so neither `--inspect` nor
Playwright's `_electron` can attach to a packaged app (and attaching would cost startup time anyway). App mode measures
the packaged app with no debugger: the app writes `hrtime` marks in bench mode and the harness reads them.

| file | what it does |
|---|---|
| `app.ts` | launches the app (no debugger: every inspector and remote-debugging spelling refused), serves the mark sink, stops and reaps |
| `marks.ts` | the mark wire and what one launch's marks measure, with the clock calibration check |
| `schema-v2.ts` | the v2 run: samples, median and raw MAD per metric, bench mode, registered machine, harness info |
| `gate.ts` | judges a v2 run against the Part 14 budgets; `--compare` prints an ABAB pair side by side |
| `machines.ts`, `machines.json` | registered bench machines, each `trend` or `official`, matched by hardware profile |
| `stats.ts` | median (schema.ts's), MAD, nearest-rank percentile, Theil-Sen slope |
| `fake-app.ts` | a stand-in app for `--dry-run` and the tests; bench mode and marks go through the app's own `benchConfig.ts` and `benchSink.ts` |

Schema v1 (`schema.ts`, `diff.ts`) is unchanged and keeps reading and diffing v1 files (`fixtures/v1-*.json` pin its
output); the two parsers refuse each other's files.

### Bench mode in the app

The desktop app turns bench mode on only when all of these hold (`apps/desktop/src/bench/benchConfig.ts`); otherwise it
loads, registers and runs none of it:

- `GOAT2_BENCH=1`;
- `GOAT2_BENCH_MARKS` names a sink the harness already serves: a FIFO on macOS and Linux (never created, truncated or
  followed through a symlink; a regular file is refused) or a `\\.\pipe\` name on Windows;
- `GOAT2_DATA_DIR` is a folder other than the channel's own data folder, so the input driver only ever types into a
  scratch data dir.

`GOAT2_BENCH_SCENARIO` picks what the app does after its first usable window, driving the composer with
`webContents.sendInputEvent` (real input events, no debugger):

| scenario | marks | metrics |
|---|---|---|
| `startup` | process-start, ready-to-show, first-usable-window, idle-sample, scenario-done | A1, A5, A5b, A6 |
| `first-word` (default) | + send, thread-created, first-word, key-timings | + A3, A4, A8, C8 |
| `typing` | + key-timings (a longer text, not sent) | + A8, C8 |
| `soak` | mem-sample every `GOAT2_BENCH_SAMPLE_MS` until the harness stops the app | A12 |

Every sample is a cold launch running the scenario plus a warm relaunch of the same data dir (A2). A1 and A2 run from the
harness's `hrtime` at spawn to the app's first-usable-window mark (the same monotonic clock; each launch checks the
calibration and fails the sample on a miss). A3, A4, A8 and C8 are durations the preload measured on the renderer's own
clock: the Enter keydown that sends to the new thread's first user row (A3) and to the first assistant word (A4), a
composer keydown's handlers (C8, p99) and keydown to the next frame (A8, p95). A5 is the resident memory of the app's
and its host's process trees at the idle sample; A5b the renderer's private memory and A6 the CPU of the app's
processes over the 60 s idle window. A12 is the Theil-Sen slope of the app's working set over the soak, in MB per hour.

Measured by `--mode app` now: A1, A2, A3, A4, A5, A5b, A6, A8, C8, A12. A7, A9, A10, A11 and B1/B2 have v2 rows and
budgets; their producers are later slices.

### Budgets (gate.ts)

| metric | budget | metric | budget |
|---|---|---|---|
| `A1_cold_start_s` | <= 1.75 s | `C8_key_handler_p99_ms` | <= 4 ms |
| `A2_relaunch_s` | <= 0.95 s | `A9_ghost_weight_mb` | == 0 MB |
| `A3_thread_created_ms` | <= 180 ms | `A10_per_thread_mb` | <= 4.5 MB |
| `A4_first_word_ms` | <= 350 ms | `A11_long_thread_cold_ms` / `_cached_ms` | <= 75 ms / 16 ms |
| `A5_at_rest_mb` | <= 450 MB | `A12_soak_slope_mb_per_h` | <= +20 MB/h |
| `A6_idle_cpu_pct` | <= 0.45 % | `B2_sidecall_tokens` | == 0 |
| `A7_under_load_mb` | <= 1450 MB | `A8_typing_lag_p95_ms` | <= 50 ms |

A budget binds only an **official** run (a machine registered `official` in `machines.json`, a clean preflight,
`--drop-caches`, the full 60 s idle window): a breach exits 1. Every other run is **trend**: the gate reports a breach
and exits 0. MAD is shown next to every median and flags a noisy metric; it never decides the gate. No machine is
registered `official` yet: register one (dedicated bench user, the clean-machine checklist above) to make `--official`
possible.

```sh
# Harness check without a packaged app (fake-app.ts):
node scripts/bench/ademark/run.ts --mode app --dry-run --scenario first-word --gate

# One build, 7 samples (trend on an unregistered or trend machine):
node scripts/bench/ademark/run.ts --mode app --app "<GOAT 2.app>" --sha <sha> --out run.json --gate

# Two builds interleaved ABAB, 7 samples each, then the side-by-side table and both gates:
node scripts/bench/ademark/run.ts --mode app --app <before.app> --sha <before-sha> --app-b <after.app> --sha-b <after-sha> \
  --out before.json --out-b after.json
node scripts/bench/ademark/run.ts --mode gate --run before.json --compare after.json

# A 60 minute soak (A12):
node scripts/bench/ademark/run.ts --mode app --app "<GOAT 2.app>" --sha <sha> --scenario soak --runs 1 --out soak.json
```

A seeded data dir (`--seed-data-dir`, copied fresh for every launch) skips first-run screens so the composer is usable
at once. The app always gets a free host port, never its channel's own, so a GOAT already running on the machine is left
alone.

