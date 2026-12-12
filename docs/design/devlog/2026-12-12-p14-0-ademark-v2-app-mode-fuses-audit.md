# P14-0: ADEMark v2 no-debugger app mode and post-sign Electron fuses 7/7 audit

## Goal

One Ready PR against `goat2` (not merged by this lane) that:

1. Measures the packaged desktop app without a debugger. Electron Fuses 7/7 turn
   `EnableNodeCliInspectArguments` off on release builds, so neither `--inspect` nor Playwright `_electron`
   can attach. The app instead writes structured `hrtime` marks to a FIFO or file named by
   `GOAT2_BENCH_MARKS`, and `scripts/bench/ademark/run.ts --mode app` launches the app, reads the marks and
   writes a schema v2 run (median and MAD over 7 samples, ABABAB order for two builds) judged against the
   Part 14 budgets.
2. Proves on the final, signed binaries of all three desktop platforms that all 7 managed fuses hold, failing
   loudly on any flipped fuse, with the Linux ASAR integrity exception written down and checked.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `7b0ec1c7307be4428530fdf47f7ab316630a4968` (2026-12-12). The Part 14 PRD named in
the brief is not in this repository; scope, metric list and budgets come from the lane brief (reported by the
origin thread, 2026-12-12). Inferred from reading code at the baseline:

- `scripts/bench/ademark/` is schema v1: relative gates only (A1 +5%, A5 +30 MB, A6 +0.15 pp, two zero budgets),
  medians only, `--mode preflight|host-boot|diff`. No app launch, no marks, no MAD, no machine registry.
- `apps/desktop` has no bench instrumentation. Hooks it can use: `win.once("ready-to-show")`
  (`apps/desktop/src/main.ts:623`), the trusted `goat2:host-info` handshake the preload makes
  (`apps/desktop/src/preload.cts:73-78`, `apps/desktop/src/main.ts:672-690`), Perf-R1 idle reclaim
  (`apps/desktop/src/window/idleMemoryReclaimWindow.ts`), and stable DOM hooks the e2e suite already relies on:
  `[data-testid="composer-editor"]` (with `aria-disabled`) and
  `[data-timeline-row-kind="message"][data-message-role="assistant"|"user"]`.
- The host inherits `...process.env` from main (`apps/desktop/src/main.ts:303`): bench variables must be dropped
  from the host's environment.
- Release fuse policy: RunAsNode, NODE_OPTIONS, inspect args and file:// privileges off; cookie encryption, ASAR
  integrity and only-asar on (`apps/desktop/scripts/electron-fuses-config.ts`). `scripts/prove-electron-fuses.ts:10-13`
  and its `makeApp(..., { runAsNode: true })` still describe the pre-Forge release policy (RunAsNode on, "B1
  blocker"); the shipped policy has had RunAsNode off since Forge Track A.
- Release verification already reads the fuse wire on all three platforms (`scripts/release/desktop-fuses.ts`
  through `scripts/release/verify-release-artifacts.ts` mac/linux/windows), on the notarized .app from the DMG/ZIP,
  the Linux tarball's exe and the exe installed from the (possibly SignPath-signed) NSIS installer. Gaps:
  - `readElectronFuseWire` = `@electron/fuses` 2.1.3 `getCurrentFuseWire`, which stops at the first sentinel
    (`findSentinels(handle, true)`): the second slice of a universal macOS binary is never read.
  - The wire version byte and wire length are not checked; a REMOVED or INHERIT state reads as a plain mismatch
    without saying the wire is malformed.
  - Linux: `desktop-fuses.ts` says Linux Electron does not check ASAR integrity; nothing in the report says which
    check was waived and why.
  - Windows: nothing ties the fuse readout to the signed exe. With `GOAT2_SIGNPATH_REQUIRED=on` (or a dry run with
    SignPath on) the audited exe must carry an Authenticode signature, otherwise the readout is of a pre-sign file.

## Plan (class C4: release verification, security fuses, a new env-gated desktop path)

### Pillar 1: desktop marks (`apps/desktop/src/bench/`)

- `benchMarks.ts` (main): `benchMarksConfig(env)` returns `null` unless `GOAT2_BENCH_MARKS` is a non-empty
  absolute path. `null` means no module state, no file, no IPC handler, no timer, no listener, and no `bench`
  field in the host-info answer, so the preload installs nothing. Every call site is `bench?.x(...)` (optional
  chaining skips argument evaluation).
- Sink: one async write stream (append for a file, write for a FIFO or a Windows named pipe), NDJSON lines
  `{"v":1,"mark":<name>,"t":"<process.hrtime.bigint() ns>","pid":<n>,"data":{...}}`. A write error is logged once
  and stops the sink; the harness fails the sample on a missing mark.
- Marks: `process-start` (with `uptimeMs`), `ready-to-show`, `first-usable-window`, `send`, `thread-created`,
  `first-word`, `idle-sample` (A5b private memory and A6 app CPU after a 60 s idle window), `mem-sample` (A12 soak,
  only with `GOAT2_BENCH_SAMPLE_MS`), `key-timings` (C8 handler ms, A8 key-to-frame ms), `scenario-done`,
  `scenario-error`. Renderer-side marks travel over one IPC channel registered only in bench mode, accepted only
  from a trusted app top frame (`trustedInvoke`), with a closed name list and numeric data; main stamps `t` on
  receipt.
- Preload (`preload.cts`, only when host-info says `bench: true`): a MutationObserver for the usable composer
  (present, not `aria-disabled`, host endpoint ready), and after main's `send` command the first user row
  (`thread-created`) and the first non-empty assistant row (`first-word`); window-level keydown capture and bubble
  listeners on composer targets (C8 handler duration, A8 keydown to next frame); `process.getProcessMemoryInfo()`
  for A5b.
- Driver (main, bench mode only, `GOAT2_BENCH_SCENARIO=startup|first-word|typing|soak`): real input through
  `webContents.sendInputEvent` (no debugger, no CDP): focus the composer, type, Enter.

### Pillar 1: harness (`scripts/bench/ademark/`)

- `stats.ts`: median, MAD, nearest-rank percentile, Theil-Sen slope (A12 in MB/h).
- `schema.ts`: schema v2 next to v1 (v1 files still parse and diff). v2 adds `mode` (trend|official),
  `machineId`, `harness` {kind, order, samples}, per-metric `mad`, absolute budgets: A1 <= 1.75 s, A2 <= 0.95 s,
  A3 <= 180 ms, A4 <= 350 ms, A5 <= 450 MB, A6 <= 0.45 %, A7 <= 1450 MB, A8 <= 50 ms, C8 <= 4 ms, A9 == 0 MB,
  A10 <= 4.5 MB, A11 <= 75 ms cold / 16 ms cached, A12 <= +20 MB/h, B1 hello tokens (report), B2 side-call tokens == 0.
- `gate.ts`: judges one v2 run against the budgets; `official` fails on a breach, `trend` reports it.
- `machines.json` + parser: registered bench machines (id, mode trend|official, profile match).
- `app.ts` + `run.ts --mode app`: per sample a fresh scratch data dir (optionally seeded), HOME and TMPDIR, a FIFO
  (POSIX `mkfifo`; Windows named pipe) opened before spawn, the app's own executable started with a built
  environment (no inherited `GOAT2_*`, `NODE_OPTIONS`, `ELECTRON_RUN_AS_NODE`), refused if any argument or variable
  would open an inspector or remote debugging; cold launch (A1), warm relaunch (A2), scenario marks, tree RSS at
  rest (A5), stop with SIGTERM then the process group, no leftover process. `--app-b` interleaves two builds ABABAB
  and writes both runs. `--dry-run` drives `fake-app.ts`, which writes the same marks.

### Pillar 2: post-sign fuses 7/7

- `scripts/release/audit-electron-fuses.ts`: reads every fuse sentinel in the binary (at most 2, one per universal
  slice), checks version 1, wire length and all 7 managed fuses per slice against the release policy, cross-checks
  slice 0 with `getCurrentFuseWire`, records signature presence (Mach-O `LC_CODE_SIGNATURE`, PE security
  directory), the ASAR integrity binding (macOS Info.plist, Windows exe resource) and the Linux exception (fuse must
  read ENABLE, Electron does not enforce it on Linux, `OnlyLoadAppFromAsar` and the release checksums cover the
  archive). An AppImage is refused with "extract first". The CLI exits 1 on any issue.
- `desktop-fuses.ts` uses it, so `verify-release-artifacts` mac/linux/windows report "Electron fuses 7/7". Windows:
  the release verify steps pass whether signing is enforced (`GOAT2_SIGNPATH_ENABLED`, `GOAT2_SIGNPATH_REQUIRED`,
  `DRY_RUN` through `isSigningEnforced`); enforced means the installed exe must be signed.
- `scripts/prove-electron-fuses.ts`: release cases use the shipped policy (RunAsNode off): the helper launch is
  ignored; a `control-run-as-node` copy with the fuse on shows the launch works without it; a post-sign case runs
  the audit on the signed release copy.

### Acceptance and commands

- RED->GREEN tests: mark parser and v2 gate evaluator (median/MAD, pass and fail per budget), zero-overhead no-op
  with `GOAT2_BENCH_MARKS` unset (no fs call, no IPC handler, no listener, host-info unchanged), fuse audit passing
  on the release wire and failing on `RunAsNode=ENABLE`, `EnableNodeCliInspectArguments=ENABLE`, a mismatched second
  slice, a wrong version byte, a missing sentinel, an AppImage, and an unsigned exe when signing is enforced.
- `node --test scripts/bench/ademark/*.test.ts`, `node --test scripts/release/*.test.ts scripts/verify-electron-fuses.test.ts`,
  `pnpm --filter @goat2/desktop test`, `pnpm -r typecheck`, `pnpm check:ratchets`,
  `pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts`, `actionlint` on changed workflows,
  `node scripts/bench/ademark/run.ts --mode app --dry-run`, `node scripts/prove-electron-fuses.ts` on the
  repository's Electron.app (macOS).

