# 2026-12-10 P4-A follow-up: desktop cold-start boot hardening

Lane: `goat2_p4a-desktop-boot`. Base: `origin/goat2` at `989a6c43d7`. Class: C2 (desktop main-process boot order; no
IPC channel, preload contract or handler semantics change).

## Audit (what P4-A / P4-A2 already landed)

Read on the base, every line before the first `createWindow()` and the ready handler:

- Landed: no `goat2-host version` child at module load (`app/shippedHostVersion.ts`, async, host starts wait);
  windows load at once with no host wait or host reload (`window/appWindowLoader.ts`); the default browser session is
  primed without an await; the login-shell probe (async `spawn`), the passkey bridge and the host version only gate
  host starts (`mainReady.ts` `beginDesktopHostStart`); CLI shim sync and protocol-client registration wait for the
  first paint (SB-01); subsystems load from a lazy chunk (SB-02).
- The two `reload()` calls left in `main.ts` are the person's menu command and renderer crash recovery (kept, pinned
  by `mainBootNoReload.test.ts`).
- Remaining sync work before the window: small file reads (`build-info.json`, `host-owner-id`, window state, the
  shell-environment cache) and `mkdirSync` of the logs folder. They stay: each is one small local read the first
  window needs.

## Open items found and fixed

1. **git at module load.** An unpackaged run without `build-info.json` ran `git rev-parse` twice and
   `git status --porcelain` with `execFileSync` while `main.ts` loaded, before Electron's ready event (the P4-A
   devlog's open gap 2). Measured on this 20k-file checkout: `git status` 31-73 ms warm; more on a cold disk.
   `app/readBuildInfo.ts` now returns the file or an "unknown" placeholder at once and runs the three calls with
   `execFile` side by side; `main.ts` takes the answer through a callback that updates `build` (read by
   goat2:host-info), the version label, window titles and the About panel. Trade-off: a page whose preload asked
   goat2:host-info before git answered shows "unknown" for the build until its next load (unpackaged runs only).
2. **Boot chunk over budget on the base.** `bootBundle.test.ts` failed on `989a6c43d7`: 203,744 bytes against the
   200,000 SB-02 budget (growth across several 2026-12-09/10 merges). `tray/stopComputerUse.ts`,
   `tray/trayMenuPayload.ts` and `shell/fileDrag.ts` are reached only through the installed tray or renderer IPC (no
   window exists before `installSubsystems()`), so they moved to `mainSubsystems.ts` and are called through `lazy.*` /
   `b.lazy()`. Boot chunk now 196,346 bytes; the three modules are on the test's lazy list.
3. `main.ts` dropped seven unused imports (`execFileSync`, `randomUUID`, `readFileSync`, `writeFileSync`, `mkdir`,
   `writeFile`, `hostname`) and shares one helper-location object for the four helper envs: 999 -> 979 lines.

Invariants kept: `previewManager.setMainWindow(win)` in `window/attachMainWindow.ts` (#4896); `mainPostPaint` and
`startupImportGraph` pins (#4879) unchanged and green.

## Verification

- Red first on the base: `mainBootNoReload.test.ts` "runs no synchronous child process while main.ts loads" and
  `app/readBuildInfo.test.ts` (new API) fail on `989a6c43d7`; `bootBundle.test.ts` budget fails on the base itself.
  All pass on the branch.
- `cd apps/desktop && pnpm test`: 1345 tests, 1339 pass, 1 fail, 5 skipped. The failure, "ScreenRelay emits
  deduplicated screen_tab_favicon ...", fails the same on the base (from #4915) and is not touched here.
- `pnpm -r typecheck` exit 0 (with `NODE_OPTIONS=--max-old-space-size=8192`: the default heap ran out in `apps/web` on this 15 GB VM), `pnpm check:ratchets`, `node scripts/check-discipline.ts 989a6c43d7 HEAD`
  (0 findings), `python3 scripts/v1-lift.py --check` (0 problems).

NOT RUN: a packaged app start or timed Electron boot probe on this Linux VM; Windows and macOS runs.

## Review (one round, read-only)

Requested gate: Codex `xai/grok-4.7` xhigh. It stopped with 402 (Grok Build balance exhausted); `cursor/grok-4.7` was
refused (unauthorized). The round ran on Codex `gpt-6.1-terra` xhigh (the AGENTS.md lane reviewer) on `b60476c8f8`:
PASS, no P0/P1. It confirmed every `lazy` use is reached only after install (renderer IPC needs an app window, tray
actions need the installed tray, early quits are guarded) and no TDZ in the callback. P3 taken: `desktop.log` now logs
git's answer, so a startup line written before it is not the session's only identity. GOAT v1 (`DesktopAppIdentity.ts`
at `aff016ec448`) reads a commit override or the packaged commit and reports none for an unstamped checkout; this
slice keeps GOAT 2's git description, off the boot path.
