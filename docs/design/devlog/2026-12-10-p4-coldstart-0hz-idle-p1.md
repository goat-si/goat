# 2026-12-10 P4 cold start and 0 Hz idle: async CLI shim versions, parked waits/alerts/memory loops (Lane P-1)

Lane: `goat2_p4-coldstart-0hz-idle` (mac-studio). Base: `origin/goat2` at `5dbfa52bff`. Class: C2 (desktop main-process
startup work; three host-core maintenance loops and one goat2-host-kit helper; no contract, IPC or schema change).

## Audit (what P4-A / P4-B already landed on the base)

Read at `5dbfa52bff`, against the lane brief:

- Desktop: no `goat2-host version` child at module load (`app/shippedHostVersion.ts`, #4695); windows load at once and
  are never reloaded for the host (`window/appWindowLoader.ts`; the two `reload()` calls left are the menu command and
  crash recovery, pinned by `mainBootNoReload.test.ts`); the browser session, passkey bridge and login-shell probe
  gate host starts only; no git child before the first window (#4920); CLI shim sync and protocol registration wait
  for the first paint (SB-01).
- Host: `process_identity`, the zombie check and the engine group RSS read the kernel, no `/bin/ps` (#4719, #4916);
  `StallRecorder` ticks only while runs or commands are in flight (#4719, SB-06); serve-first startup behind
  `StartupBarrier` with `settle_interrupted_runs` before `resume_queued_runs` (#4719); card flusher and attention
  writer park (#4916); the auto-settle sweep waits a 30 s grace (#4916); no model hash before serving (SB-03).
- `/bin/ps` still spawned by `goat2-engine-{claude,codex,sdk}` `group_rss_bytes` and the macOS marked-process scan:
  engine crates, outside this lane's host scope, and not on the host's idle or start path (the host sampler reads the
  native snapshot for sessions with `uses_os_group_rss`).

## Gaps found and fixed

1. **Desktop: CLI shim versions blocked Electron's main process.** `syncCliShimsAtStartup` (after first paint) ran
   `execFileSync(<shim>, ["version"])` then `--version`, 2 s timeout each, for every regular-file shim in
   `~/.local/bin`: up to 12 s with all windows frozen. It is now `async`: the regular-file shims' versions are read
   side by side with `execFile` (same flags, timeout, parsing), then the unchanged locked sync runs against those
   answers. A regular file is never replaced, so a version read just before the lock only decides a diagnostic.
2. **Host: three loops woke an idle host.** New `goat2_host_kit::util::GatedInterval`: parks on a `Notify` with no
   timer while `busy()` is false, ticks every period (first tick one period later) while it is true; a wake sent
   before the park is kept.
   - Attention settle timer (`bot/alerts.rs`, every 2 s): busy while events wait for a sequence; `noted` wakes it.
   - Bot waits poller (`bot/waits.rs`, every 5 s): busy while a wait or a wake delivery is pending; creating a wait
     wakes it.
   - Engine memory sampler (`core/host_background.rs`, every 10 s): busy while an engine session is registered;
     `engine_groups_changed` (after every register and end) wakes it.

## Open gaps

- `bot/expiry.rs` still sweeps every 5 s (open agent asks from cards, `bot/pending_escalations/` files, proposals):
  three sources to wake it from; left for a follow-up.
- Minute-scale loops (pressure sampler's adaptive schedule, Pen card-hold reconcile 60 s, mailbox TTL 10 min) are
  unchanged.
- Engine-crate `/bin/ps` (above).

## Verification


Red first (each failed on the code before its fix, then passed):

- `cliShim.test.ts` "reads a regular-file shim's version without blocking the event loop" and "reads the
  running-service guard after the background version reads": both fail on the base `cliShim.ts` (the sync returns
  only after the probe's 2 s timeouts, and a guard read before the reads lets the link move); pass on the branch.
  First version of the first test (fixed sleep) failed on the base with the event loop held for 725 ms.
- "gives the version probe a closed stdin": fails on `ac4bf0b6ab` (the review P2: `execFile` left stdin open, the
  probe timed out), passes after.
- `cargo test -p goat2-host-kit --lib -- gated_interval`: 2 passed (paused clock: 0 wake-ups in an idle minute, one
  per period while busy, parked again after at most one tick, a wake sent before the park kept, a stray wake never
  ticks).

Gates on this Mac (macOS, head `159fa501ed`; Rust unchanged since `ac4bf0b6ab`):

- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib -- bot::waits bot::alerts memory sample`: 101 passed.
- `cargo test -p goat2-host --test memory_sampler_perf --test memory_budget --test bot_runtime --test serve_first
  --test admission`: 24 + 102 + 1 + 2 + 2 passed.
- `cargo clippy --workspace --all-targets --locked -- -D warnings` exit 0 (on `ac4bf0b6ab`); `cargo fmt --all --check`.
- `pnpm --dir apps/desktop test`: 1433 tests, 1427 pass, 0 fail, 6 skipped. `pnpm -r typecheck` exit 0.
- `pnpm check:ratchets` exit 0 (host-core-src-lines 151435 / 159252, +40); `node scripts/check-discipline.ts
  origin/goat2 HEAD` 0 findings; `python3 scripts/v1-lift.py --check` 0 problems.

NOT RUN: the full `goat2-host-core` and `goat2-host` suites; Linux and Windows runs; a packaged app start or an
ademark idle-wakeup measurement of a running host (the 0 Hz claim rests on the paused-clock tests and on the busy
predicates read above).

## Review (one round, read-only)

Codex `gpt-6.1-terra` xhigh on `ac4bf0b6ab`: PASS-with-P2, no P0/P1. Both P2s fixed with tests (above): the
service-host guard is read after the version reads (`runningServiceHost` may be a function, main.ts passes one), and
the probe child's stdin is closed. Noted, kept: the waits poller's first poll after start or a new wait now comes one
period (5 s) later instead of at once; due times are already 5 s granular. The reviewer found no GOAT 1 counterpart for
these loops or the shim sync in `packages/v1`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p4-coldstart-0hz-idle` | Lane P-1 | this slice | see PR |
