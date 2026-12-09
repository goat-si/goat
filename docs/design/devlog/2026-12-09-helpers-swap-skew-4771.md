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
