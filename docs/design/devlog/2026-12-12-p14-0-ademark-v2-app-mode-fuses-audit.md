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

## Decisions

- **A-gate (Codex `xai/grok-4.7` xhigh, thr_b37f227fc4d4adc10ea590e33a80712c): FAIL, 5 P1s, all adopted.** The plan above
  is amended as follows; where this section and the plan differ, this section wins.
  1. *Bench mode is a new surface on the signed app.* It turns on only with `GOAT2_BENCH=1` and `GOAT2_BENCH_MARKS`
     naming a sink that already exists as a FIFO (POSIX: `lstat` says FIFO, opened `O_WRONLY|O_NONBLOCK|O_NOFOLLOW`,
     never created or truncated) or a Windows named pipe the harness serves; a regular file, a symlink or a missing
     path refuses bench mode. It also needs `GOAT2_DATA_DIR` set to a folder other than the channel's default, so the
     input driver can only type into a scratch data dir. `GOAT2_BENCH*` is deleted from the host's environment after
     the spread. With any condition unmet the config is `null`: no module state, IPC handler, timer, listener or
     host-info field, and the preload installs nothing.
  2. *Receipt stamps cannot carry C8, A8, A3 or A4.* The preload measures them on one renderer clock and sends
     durations in `data`: C8 keydown handler time, A8 keydown to the next frame, A3 `send` (the Enter keydown that
     sends) to the first user row (`thread-created`), A4 `send` to the first non-empty assistant row (`first-word`).
     Main-stamped `t` (decimal `process.hrtime.bigint()` ns, BigInt math in the harness) is used only for A1/A2.
     Every sample checks clock calibration: `process-start.t - uptimeMs` must not precede the harness spawn time by
     more than 50 ms, nor `process-start.t` precede it at all; a miss fails the sample.
  3. *Harness open order and reaping.* POSIX: `mkfifo`, the harness opens the read end `O_RDWR` (never blocks, never
     EOF) before spawning. Windows: the harness listens on the named pipe before spawning. The app is spawned in its own
     process group (POSIX), stopped with SIGTERM (no quit prompt for a signal), and after a deadline its group and the
     scratch `host.json` host's group are killed (the host is spawned detached, outside the app's group). Windows uses
     `taskkill /T`, then `/F`, then the host pid. Every debugger spelling is refused: `--inspect*`,
     `--remote-debugging-port`, `--remote-debugging-pipe`, `--js-flags`, `NODE_OPTIONS`, `ELECTRON_RUN_AS_NODE`,
     `GOAT2_DEV_INSPECT`. Two builds run ABAB...: each build gets exactly `--runs` samples (7 by default), so the
     medians are over equal counts; MAD is raw (unscaled), reported, never a gate.
  4. *Schema v2 stays out of v1.* `schema.ts` and `diff.ts` are unchanged (a v1 fixture test pins that an existing
     run file still diffs). v2 lives in `schema-v2.ts` with its own parser; absolute budgets live only in `gate.ts`.
  5. *Presence is not a post-sign proof.* Signature presence (Mach-O `LC_CODE_SIGNATURE`, PE security directory) is
     reported only. With signing required the audit runs `codesign --verify --strict` on the Electron Framework (not
     ad-hoc; the team when given) or Get-AuthenticodeSignature through `windows-signing.ts`; a fuse byte patched after
     signing fails it.
- **Windows enforcement placement (deviation from the A-gate's suggestion, with reason).** The A-gate suggested passing
  `GOAT2_SIGNPATH_ENABLED/REQUIRED` into the Windows verify step. That step runs before the evidence uploads, and
  `docs/operations/windows-signpath.md` requires a leg that SignPath did not fully sign to keep its signed files as
  evidence. So the verify step requires a valid signature only on an exe a signing step reported signed, and a new step
  after the uploads ("Audit Electron fuses 7/7 on the signed desktop exe") runs the audit with `--signing-from-env`
  (`isSigningEnforced`: SignPath on and a dry run, or `GOAT2_SIGNPATH_REQUIRED=on`). `goat2-release.yml`
  (SignPath off) is unchanged: its Windows legs stay unsigned on purpose.
- **Linux ASAR integrity exception.** Recorded in the report only while `EnableEmbeddedAsarIntegrityValidation` and
  `OnlyLoadAppFromAsar` both read ENABLE; if either is off, its own fuse issue fails the audit.
- **What `--mode app` measures now:** A1, A2, A3, A4, A5 (app tree plus the scratch host tree), A5b, A6 (Electron
  processes over the idle window), A8, C8 and, with `--scenario soak`, A12. A7, A9, A10, A11 and B1/B2 have schema v2
  rows and budgets; their producers are later slices and merge their medians into the v2 run.
- **GOAT 1:** no bench harness and no fuse flip in app code (reported by the A-gate); this slice is new, not a port.
- **Line budget (ratchet `file-lines-over-1000`, max 0).** `main.ts`, `preload.cts` and `verify-release-artifacts.ts` sat at
  995, 999 and 997 lines. The bench wiring moved to `apps/desktop/src/bench/mainBench.ts` (5 lines left in `main.ts`) and
  `apps/desktop/src/bench/benchProbe.ts` (one conditional `require` in `preload.cts`, bundled into `preload.cjs`); the
  release calls stay on their original lines. No ratchet changed.
- **Two main.ts invariants kept, two A-gate wishes bent.** `startupImportGraph.test.ts` requires every `ipcMain` handler
  at `main.ts`'s top level, so `goat2:bench-renderer` is always registered and returns at once without bench mode (one
  inert listener). `mainBootNoReload.test.ts` allows one `await` in the ready handler (the subsystem chunk), so nothing
  waits for the bench chunk: `mainBench.ts` chains every use on its load and stamps marks with the event's own time.
  `bootBundle`: the boot chunk grows by 115 bytes (149,427 to 149,542); `desktopBench.ts`, `benchConfig.ts` and
  `benchSink.ts` load in their own chunk only when a `GOAT2_BENCH*` variable is set.
- **C-gate round 1** on `9a2d58ba41`: R1 Codex `xai/grok-4.7` xhigh (thr_406cc99df963897795f961b45df83bdc) FAIL, R2
  Codex `anthropic/claude-opus-5-5` xhigh (thr_406ac99df96306a095fb61b45df83bdc) FAIL; one P1 each, both fixed in
  `2d766a42f4`:
  - R2 P1: first-word fired when an assistant row mounted, on its hidden "GOAT" author heading
    (`apps/web/src/components/chat/TimelineAssistantRows.tsx:141`). It now reads only the answer body
    `[data-thread-find-text="true"]`, rendered once the message has text, and ignores "(empty response)".
  - R1 P1: the data-dir guard compared resolved strings, so a symlink or junction to `~/.goat2`, or a `HOME` pointing
    elsewhere, passed. It now compares folder identity (`dev:ino`) with every channel's data folder under `HOME` and
    the account's home, requires the folder to exist, and refuses a folder whose `host.json` names a running host.
  - P2/P3 also fixed: process-group leftovers after a clean exit fail the sample; the probe is no longer installed once
    bench mode was refused; any `GOAT2_BENCH*` variable triggers the host scrub; renderer reports chain on the bench
    load; pending keydowns are bounded; the sink closes a refused fd (`O_NOCTTY` added); typing stops after
    scenario-error; zero budgets (A9, B2) are equalities and only A12 may be negative; fuse sentinels are deduplicated;
    `prove-electron-fuses` `release-audit` also runs `codesign --verify --strict`.
  - Not changed (R1 P3, inferred): a sentinel cannot be found twice across a chunk overlap (a match in chunk i starts
    before chunk i+1); the dedupe and a straddling-sentinel test pin it anyway.
- **C-gate round 2** on `56895d9134`: R1 PASS, R2 PASS, no P0/P1. Fixed forward in `97e162b680`: R1 P2, the stray
  process-group harness test now gives the app a bounded 10 s stop grace (on a loaded machine the 1 s grace turned the
  app's clean exit into a group kill, so the sample still failed but named the app pid instead of the stray group);
  R2 P3, the live-host refusal reads `host.json` synchronously when `main.ts` starts (`bench/liveHost.ts`), before this
  app starts its own host. R2 P3 "a page that loads before the bench load settles keeps the probe" left as is (reviewer:
  acceptable; its listeners are bounded and main drops its reports).
- **Merge of `origin/goat2` `e4d2a513d2`** (`faaab390e1`): `verify-release-artifacts.ts` conflicted with P14-7's
  `checkPreparedCompileCache` line; both kept, with this slice's two fuse calls back on single lines (999 lines). The
  merge also added a line to `main.ts`, so its `bench?.watchWindow(win)` line moved into `mainBench.ts`: the bench
  attaches to the app window that sends the first trusted report, and marks the first BrowserWindow's ready-to-show
  through `app.once("browser-window-created")` (`main.ts` 1000 lines, 4 bench lines).


## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/a1e75d35` | P14-0 lane | this slice; `origin/goat2` `c7b8b1fd6d` merged in | see the PR head (2026-12-13) |

## Verification Proofs

Observed on `faaab390e1` (round-2 fix-forwards plus the `origin/goat2` `e4d2a513d2` merge; the devlog commit after it
changes no code), macOS 26 arm64:

- `node --test scripts/bench/ademark/*.test.ts`: 88 pass, 0 fail (v1 fixture diff byte for byte; dry-run launches
  through a real FIFO; host and process-group reaping; calibration miss; regular-file refusal; ABAB and soak runs).
- `node --test scripts/release/*.test.ts scripts/verify-electron-fuses.test.ts`: 247 tests, 238 pass, 0 fail, 9 skipped
  (existing Windows-only, `pwsh`, `actionlint` and scratch-binary skips).
- `apps/desktop`: `node --test src/bench/*.test.ts` plus the IPC, startup-graph, boot, post-paint, preload and boot-bundle
  suites: 89 pass, 0 fail. Full `pnpm --filter @goat2/desktop test`: 1786 tests, 1779 pass, 1 fail, 6 skipped. The
  failure (`src/runtime/compileCache.test.ts` "a launch uses the shipped entry as it is", from P14-7 #5580) fails the
  same way on a pristine export of `origin/goat2` `e4d2a513d2` on this machine; this slice does not touch
  `src/runtime`. `ScreenTabChromium` (real Chrome) hit `ENOTEMPTY` removing its profile folder once; alone its 4 tests
  pass. Earlier on `9a2d58ba41`: 1759 pass, 3 timing failures, all green when rerun alone.
- RED before GREEN: the universal-slice and post-sign `desktop-fuses` tests failed on the baseline `desktop-fuses.ts`; the
  Windows workflow test failed without the new step; the first-word body test failed on the pre-fix probe; the
  symlink/missing-folder bench test failed on the pre-fix controller.
- `node scripts/prove-electron-fuses.ts --electron-app <Electron 45.5.0.app> --work <scratch>`: 15/15 PASS, including
  `release-helper` (RunAsNode off ignores `ELECTRON_RUN_AS_NODE`), `control-run-as-node`, `release-audit` (7/7 and
  `codesign --verify --strict`) and `control-audit` (0/7).
- `node scripts/bench/ademark/run.ts --mode app --dry-run --scenario first-word --gate` and `--ab --scenario typing`:
  schema-valid v2 runs, gate PASS (trend), ABAB table.
- `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: exit 0 (`file-lines-over-1000` 0/0: `main.ts` and `preload.cts`
  1000 lines, `verify-release-artifacts.ts` 999). `pnpm check:frontend --changed origin/goat2`: exit 0.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: a packaged GOAT 2 app in `--mode app` (no release build on this lane machine, and launching a GUI app here would
take over the person's screen); the Windows named-pipe path and the Windows/Linux packaged audits outside their unit
fixtures; a real SignPath-signed or notarized artifact through the audit; `actionlint` (not installed here; the
workflow-lint job checks the workflow change).

## Open Gaps

1. First packaged-app run of `--mode app` (owner or lane G on a release build): confirm the composer drive and the
   timeline hooks on the real UI, seed a data dir past the first-run screens, and register an `official` machine in
   `machines.json`.
2. Producers for A7, A9, A10, A11 and B1/B2 (later Part 14 slices) merge their medians into v2 runs.



