# Forge wrapper starts the GUI app instead of Node (#4288)

## Goal
In the packaged macOS app, forge `git`/`gh`/`glab` commands run without a GOAT 2 icon flashing in
the Dock, and they actually run. Every place that starts the app's own Electron binary is audited for
the same mistake, in GOAT 2 and (findings only) GOAT 1.

## Baseline & Audit Evidence
Baseline `origin/goat2` 2d7cd84b0a (2026-12-07). No open PR touched this.

- Reported (owner, juns-macbook-pro, nightly `.4`): short-lived `GOAT 2 (Nightly)` processes with
  LaunchServices `type="Foreground"`, parent = the forge helper.
- Inferred from code: `apps/forge-helper/src/main.ts:9` deletes `ELECTRON_RUN_AS_NODE`; then
  `apps/forge-helper/src/host/process.ts:196` runs every macOS/Linux command as
  `/bin/sh -c WATCHER_WRAPPER forge-wrapper process.execPath --no-warnings -e WRAPPER` with `env: {}`.
  In the packaged app `process.execPath` is the app's Electron binary, so the wrapper starts the GUI app.
- Observed now (Electron 45.5.0 from the repo, run as Node like the packaged helper, forge
  `sharedProcess` running `git --version`): under plain Node 51 ms and success; under Electron as Node
  every call ended in `VcsProcessTimeoutError`, and a LaunchServices watcher saw one new Foreground
  `com.github.Electron` app per call (3 calls, 3 apps). So the forge commands also **fail** in the
  packaged app; they do not only flash the Dock.
- Observed now: `process.helperExecPath` is empty in run-as-node mode (Electron 45.5.0), so the Helper
  path has to be derived from `process.execPath`. Setting `process.title` in a run-as-node child did not
  register any app with either the main or the Helper binary on Electron 45.5.0; no helper source sets it.
- Nightly `.4` bundle (`goat2-v0.1.0-nightly.20261207.4`, checksum verified): `<App> Helper.app` exists
  with `LSUIElement=true` and gets the same `main` entitlements as the app
  (`apps/desktop/scripts/sign-macos-ad-hoc.ts:45`); fuses: RunAsNode enabled, asar integrity enabled,
  NodeOptions and inspect disabled.

Full audit tables (GOAT 2 and GOAT 1) are in the pull request description.

## Decisions
- The wrapper child gets `ELECTRON_RUN_AS_NODE=1` only when the helper runs inside Electron
  (`process.versions.electron`); under real Node it keeps `env: {}`.
- On macOS the wrapper runs from the bundle's LSUIElement `<App> Helper` binary when it exists, as
  Electron's own `child_process.fork` does (`process.helperExecPath`), so a Node child can never become a
  Dock app. Otherwise it uses `process.execPath` with the switch.
- `processEnvironment` drops `ELECTRON_RUN_AS_NODE` (inherited or caller-supplied), so git/gh/glab and
  anything they start (editors, credential helpers) never run as Node.
- Engine, browser and speech helpers have no `process.execPath` spawn after their scrub; their runtime
  stays the main binary as Node (measured: no LaunchServices registration). No change there.
- GOAT 1 findings are recorded only; no GOAT 1 code change in this work.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_4288_forge_wrapper_run_as_node` | #4288 lane | forge wrapper runtime + audit | see PR (2026-12-07) |

## Verification Proofs
- `node --test test/host/process-electron.test.ts` (forge-helper): 3/3 pass with the fix; with the old
  behaviour restored (main binary, `env: {}`, no stripping) 3/3 fail (`''` instead of `'clean'`).
- Nightly `.4` main binary as Node running the fixed process port: 5/5 `git --version` succeed
  (about 70 ms each), 0 new LaunchServices apps.
- Nightly `.4` engine, browser and speech helpers started as the host does (main binary as Node,
  scratch data dir), each answering a protocol request (speech loads its native library): 0 new apps.
- Repo Electron 45.5.0 after the fix: 3/3 succeed, 0 new apps (before: 3/3 timeouts, 3 new apps).
- Fix commit abcf87fcad on base 2d7cd84b0a: `pnpm typecheck` exit 0; `node scripts/check-ratchets.ts` exit 0;
  `node scripts/check-discipline.ts` 0 findings.
- forge-helper tests: `test/*.test.ts` 124/124 pass. Each `test/host` and `test/v1` file run alone: all
  pass except the GitLab CLI files (`gitlab.test.ts` 14 fail, `gitlab-cli-wire.test.ts` 1 fail,
  `gitlab-rate-limit.test.ts` 1 fail, `gitlab-token-rotation.test.ts` hangs past 240 s). Each fails the
  same way with the fix stashed (base 2d7cd84b0a) on the test Mac, so they are pre-existing there and
  unrelated to this change.
- Local review: Terra xhigh light review of abcf87fcad APPROVE, no P0/P1 (P3: add a packaged smoke, gap 2).
- NOT RUN: real-binary "before" run of the forge wrapper (it would start a Nightly GUI instance against
  the live default data folder on the test Mac); a full packaged app build with this fix.

## Open Gaps
1. GOAT 1 (`origin/dev`): VCS commands inherit the server's `ELECTRON_RUN_AS_NODE`
   (`apps/server/src/vcs/VcsProcess.ts:255`, `apps/server/src/processRunner.ts:277`), and some workers run
   on the main binary as Node; findings only, for the GOAT 1 maintainers.
2. `scripts/build-dev-app.sh` smoke checks start and stop the forge helper but never run a command
   through the wrapper; a packaged forge command check would have caught this.
