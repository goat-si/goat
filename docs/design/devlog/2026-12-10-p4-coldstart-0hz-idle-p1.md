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

