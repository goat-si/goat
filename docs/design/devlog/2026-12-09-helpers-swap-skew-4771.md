# 2026-12-09 helpers shutdown, Unix swap and protocol skew (#4771)

Issue: goat-si/goat#4771. Base: `origin/goat2` `c05ee1f4a0`. Branch: `goat/41384187`. Class C3/C4
(process lifecycle, update install path, wire handshake). Scope guard: no edits to
`fleet_updater`/`runtime_install*`, the Windows service, NSIS, systemd/launchd or hc/pen sidecars.

## Plan

### Slice A: helper shutdown and process trees (Rust, Swift)

1. `Running::shutdown` (`crates/goat2-host/src/server.rs`) and `Host::shutdown`
   (`crates/goat2-host-core/src/core/host_lifecycle.rs`): stop the CUA app engine (driver and live frames hub)
   and `HelperServiceManager::global()` within a bounded budget. New `HelperServiceManager::shutdown_all`
   takes every entry's client and shuts it down; opens after shutdown are refused.
2. `HelperServiceClient` spawn site (`crates/goat2-host-cua/src/cua/helper/`): own process group on Unix,
   `ProcessTree` on Windows; shutdown kills the group or tree, not only the leader.
3. `apps/desktop/native/computer-use-helper/main.swift`: the parent-death watch (`endWithParent`) is armed in
   service mode too, so a service helper never outlives its host across an app replacement.
4. Windows embedded `cua-driver.exe` (`crates/goat2-host-cua/src/cua/driver/embedded_start.rs`): start it
   `CREATE_SUSPENDED`, assign the kill-on-close job, then resume (public resume helper split out of
   `goat2_engine_api::windows_job::own_before_resume`).
5. `ProcessTree::spawn` for browser-helper, forge-helper, speech-helper, the expo device hub (`local_host`),
   the agent-iphone `NativeDaemon` and the Python `physical_ios` sidecar; the tree closes on stop or drop so
   Windows grandchildren end too.
6. `local_host_proc.rs`: pid liveness, entry inspection and terminate implemented on Windows so stale-hub
   reaping works there.
7. `SpeechService::shutdown`: after the 5 s drain timeout, force-end the remaining sessions (their helper
   children are killed) instead of only logging.

### Slice B: Unix desktop swap and extraction (TS, Rust update staging, install script)

1. `SWAP_HELPER_SCRIPT` (`apps/desktop/src/updates/applyVerifiedUpdate.ts`): `$NEWTMP` is staged beside
   `$TARGET` before the app quits (EXDEV, ENOSPC and EROFS reported before quit); the swap is one atomic
   exchange where the OS has one, with a journal and a fallback that never leaves `$TARGET` absent;
   quarantine stripped before the swap; `WAIT` bounded; `handedOff` reset when the quit is cancelled.
2. `EROFS` maps to a read-only diagnostic instead of "needs admin"; the dead `statfsSync().readOnly` probe in
   `detectUpdateEnvironment.ts` is replaced by one that works.
3. `updateLeftovers.ts` sweeps stale `.<name>.goat2-update-*` siblings of the installed app.
4. Linux desktop `tar` entries are validated before extraction; `--no-same-owner --no-same-permissions` in
   Desktop, `crates/goat2-host-service/src/update/stage.rs` and `scripts/install-goat2-server.sh`;
   `crates/goat2-host-service/src/update/release.rs` curl gets stall detection (`--speed-time`,
   `--speed-limit`) with a larger total cap.

### Slice C: protocol skew and passkey quit (TS)

1. `packages/goat2-client/src/handshake.ts`: symmetric range check as in
   `crates/goat2-host-peer/src/hello.rs`, with distinct too-old and too-new refusals.
2. Desktop `hostSupervisor.ts` and web `newerHostUpdateCheck.ts`: an attached older host (including
   `owner: "service"`) surfaces an explicit banner, in both directions.
3. Mobile `environment-maintenance.ts`: server update discovery comes from the authenticated host
   `fleet.update.check` RPC; the GitHub HTML/Atom scraping is removed.
4. `apps/desktop/src/main.ts` `will-quit`: `desktopPasskeyController.dispose()` is awaited (bounded) so
   `pk.sock` is unlinked and `goat2-passkey-helper` reaped before `app.exit(0)`.

## Verification floor

Red-first tests per bug; `cargo test` for goat2-host-cua, goat2-host-speech, goat2-host-device,
goat2-host-screen, goat2-host-forge, goat2-engine-api and goat2-host-service; `cargo clippy`, `cargo fmt --check`;
`cargo check --target x86_64-pc-windows-msvc` for the touched crates; desktop, client, web and mobile vitest;
`pnpm -r typecheck`; `pnpm check:ratchets`; `python3 scripts/v1-lift.py --check`;
`node scripts/check-discipline.ts origin/goat2 HEAD`. Swift and Windows runtime behaviour cannot run on this Linux
machine; those are recorded as NOT RUN with the reason.

## Progress

- P: this plan (`c05ee1f4a0`).

## Audit (Terra xhigh, round 1) and how each P1 was folded in

- Every helper service generation is stopped, and the process-wide manager stays usable for a later host:
  `HelperServiceManager::shutdown_all` tracks all generations through weak references and refuses nothing afterwards.
- The phone cannot reach `fleet_update_check` today (LocalUiOnly): a read path pinned to `hosts: ["local"]` under
  `orchestration:read` was added, with the runtime method `goat2.serverUpdateCheck`.
- The atomic exchange needs a primitive a POSIX sh script can call: `renameatx_np` through `/usr/bin/perl` syscall
  488 on macOS, `mv -T --exchange` or python3 `renameat2` on Linux. A journaled two-rename fallback was built first
  and dropped after C-Gate round 1 (P1): a kill between the renames leaves no app to start, so nothing reads the
  journal. A folder app is now swapped only by an exchange (refused before quit when none exists); an AppImage file
  is replaced by one rename(2).
- Distinct handshake refusals reach the UI: `server_too_old` and `server_too_new` through the v1 client runtime.
- `ProcessTree` follows every stop path; the cua-driver keeps its one `WinChildLifecycle` job (resume only after it).

## What landed (branch `goat/41384187`)

Slice A (helpers): `1a7e4525e3`, `e8ba66cef5`, `372f196060`, rustfmt.
- `Running::shutdown` (goat2-host; the desktop host and the server binary both stop through it) calls
  `CuaAppEngine::shutdown` after `Host::shutdown`, once no session can call a tool: the live frames hub the engine
  built stops its capture process, then (bounded 8 s) the driver as when disabled and
  `HelperServiceManager::shutdown_all`, which ends each service's whole process group while its leader is unreaped.
  It moved out of goat2-host-core so that crate's line budget (`host-core-src-lines`) is untouched.
- Windows `cua-driver.exe` starts `CREATE_SUSPENDED`, joins its kill-on-close job, then resumes
  (`windows_job::resume_suspended`).
- `ProcessTree` for browser-helper, forge-helper, speech-helper, the device hub, agent-iphone and the iOS sidecar;
  speech and agent-iphone also end their Unix process group before the leader is reaped.
- `SpeechService::shutdown` ends engines still stuck in a request after the 5 s drain.
- Windows stale device hub reaping: `hub.json` records the hub's executable and write time; a process with that image
  created no later than the record is terminated on the same handle (`windows_process::terminate_if`).
- `computer-use-helper` arms its parent-death watch in every launcher mode and refuses an orphaned start.

Slice B (desktop update install): `c56c7eee63`, `0153efd0e8`, `97b305fa50`, `a3fc3a91c2`, `2af3fa5fd5`.
- The verified update moves beside the installed app before quit (EXDEV copy after a free-space check; ENOSPC,
  EROFS and EACCES become diagnostics before anything quits; quarantine stripped first on macOS).
- The swap is an atomic exchange; a folder app on a system without one is refused before quit
  (`exchangeAvailable`), an exchange failing at run time leaves the app unchanged, and an AppImage is renamed over.
- The helper waits at most 900 s and gives up on a cancel marker that `cancelHandOff()` writes when a quit is
  cancelled or the host does not detach (main.ts); `handedOff` resets so a newer update can stage.
- EROFS reports a read-only volume; Linux tarballs are listed and validated before extraction; desktop, host stage
  and install script extract with `--no-same-owner --no-same-permissions`; release downloads use stall limits.

Slice C (skew, passkeys, mobile): `7f390e61d0`, `8ff6c0323d`, `ecc9fd7df4`, `6ea710c80a`.
- Phone handshake is symmetric (`PHONE_WIRE_MIN_PROTOCOL_VERSION`), with separate too-old and too-new states.
- Desktop and web show a banner for an attached `owner: "service"` host older than the app (the host record carries
  no protocol range, so release ordering is used there).
- Desktop quit awaits passkey bridge disposal (bounded 2 s): socket closed and probes/ceremonies ended.
- Mobile asks the connected host for its update; the GitHub HTML/Atom lookup is gone. A host this app cannot
  connect to (outdated) has no authenticated source, so the phone tells the person to update GOAT on that machine
  instead of offering a version guessed from public pages.

## Verification (Linux, this branch)

- Red first, then green: helper service grandchild outlived shutdown (`shared_helper_service_shutdown_all_...`);
  stuck speech request never ended (`shutdown_ends_stuck_speech_engines_...`); host shutdown never called the
  engine (`shutdown_stops_the_computer_use_engine`, left 0 right 1); the old swap helper ignored a cancel marker
  with WAIT=0 (still waiting after 6 s); child slices recorded their own red runs (tar, read-only, handshake, banner,
  passkeys, phone policy).
- `node --test apps/desktop/src/updates/*.test.ts`: 215 passed; desktop `tsc` clean.
- client-runtime `vp test` session, phonePolicy, serverUpdateMethods: 29 passed; mobile settings: 460 passed;
  mobile `tsc` clean; `cargo test -p goat2-host-ws` phone fleet check passed.
- `cargo check --target x86_64-pc-windows-msvc -p goat2-engine-api`: passed.

NOT RUN: Windows runtime (job objects, suspended spawn, stale hub reaping) and a Windows-target check of the host
crates (`ring` needs Windows C headers here); macOS runtime of the swap (perl `renameatx_np`), the Swift helper
build and its parent watch; the iOS simulator (mobile production code changed: the coordinator captures the Hermes
screenshot on macOS); packaged-app end to end.

## C-Gate round 1 (Grok xhigh) and follow-ups

- P1 fixed: the two-rename fallback could leave the app absent with no way back; it is gone (see above).
- P2 fixed: the phone's update check asks for no runtime probes (`includeRuntimes: false`).
- P2 answered: quarantine is already stripped before quit (`stageBesideTarget`); journal path validation is moot.
- P2 follow-ups (fix forward, outside this slice): `HelperServiceManager::shutdown_all` waits on a client lock an
  in-flight RPC holds (bounded by the host's 8 s engine budget), and an open after the drain is not refused; the device
  hub and the iOS sidecar still signal only their leader on Unix (Windows jobs cover their trees); a Pen peer whose
  alias is literally `local` would be probed by the fleet check (fleet updater code, outside this slice's scope).
