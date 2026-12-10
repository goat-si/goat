# Electron fuses, ASAR integrity and zero-orphan quit (Part 4 closing lane)

## Goal
Close the Part 4 desktop security and packaging gates: Decision B1 (the RunAsNode fuse), ASAR integrity on every
shipped app, and A9: no child the host started outlives a normal quit of an app-owned host.

## Baseline & Audit Evidence
Baseline `origin/goat2` `f48419252fd` (2026-12-10).

- Inferred from code: the six security fuses and RunAsNode come from one policy
  (`apps/desktop/scripts/electron-fuses-config.ts`), flipped and read back for macOS by `scripts/build-dev-app.sh` and
  for Linux and Windows by `scripts/release/desktop-fuses.ts`.
- Inferred from code: `scripts/release/verify-release-artifacts.ts` checked fuses only for Linux and Windows
  (`checkDesktopFuses`). The macOS DMG and ZIP apps were checked for signing, notarization, entitlements and binaries,
  never for fuses or `ElectronAsarIntegrity`.
- Inferred from code: `scripts/build-dev-app.sh` accepted `GOAT2_DEV_INSPECT=1` (inspector fuse on) for Nightly and
  Stable, and `GOAT2_ELECTRON_RUN_AS_NODE=0` on every channel.
- Inferred from code: all four helpers (engine, forge, browser, speech) are started by the Rust host as the app's own
  Electron binary with `ELECTRON_RUN_AS_NODE=1` (`apps/desktop/src/backend/*HelperEnv.ts`,
  `crates/goat2-host-speech/src/speech/helper.rs`). No separate Node runtime ships in the app.
- Read-only A9 audit (Terra xhigh): the app stops an owned host by asking it, then SIGTERM to the host group, SIGKILL
  after the grace (`apps/desktop/src/hostSupervisor.ts` `stop`, `#decideEnd`), then ends the engine groups recorded in
  `host.json` (`apps/desktop/src/hostEngineGroups.ts`). Many host children lead their own process group, so the group
  signal misses them. The shared phone daemon has a null stdin and its own group
  (`crates/goat2-host-device/src/physical_ios/native_daemon.rs` `start`); only Rust `Drop` or the graceful device
  teardown ended it. The speech engine reads EOF only after its queued requests
  (`apps/speech-helper/src/main.ts`). The host's graceful shutdown is sequential (speech up to 5 s, Pen up to 8 s,
  computer use up to 8 s; `crates/goat2-host/src/server.rs` `Running::shutdown`,
  `crates/goat2-host-core/src/core/host_lifecycle.rs`), so a slow quit can reach SIGKILL before those children end.

## Decisions
- **B1: RunAsNode stays on.** Measured on Electron 45.5.0 with `scripts/prove-electron-fuses.ts`: with the fuse off,
  `ELECTRON_RUN_AS_NODE=1 <app> helper.js` (the host's helper launch) starts the app instead of the helper, so every
  helper would be gone. Turning it off needs a separate signed Node runtime or helpers moved to `utilityProcess` (the
  host, not Electron main, starts them today). `scripts/build-dev-app.sh` now refuses `GOAT2_ELECTRON_RUN_AS_NODE=0`.
- **Inspector never in Nightly or Stable:** `GOAT2_DEV_INSPECT=1` is refused there before the build starts.
- **macOS release verification** runs the same fuse policy as Linux and Windows on the DMG and ZIP apps, plus
  `Contents/Resources/app.asar` against Info.plist `ElectronAsarIntegrity`, no loose `Resources/app` and no
  `default_app.asar` (`verifyMacDesktopFuses` in `scripts/release/desktop-fuses.ts`).
- **Dual ASAR: not built.** No spec for a second archive exists in the repository. The one `app.asar` is checked at
  start (header hash) and on every read (per-file blocks); `scripts/prove-electron-fuses.ts` shows both refusals. The
  helper folders beside it are covered by the macOS code signature's sealed resources.
- **A9:** children with no way to notice a dead host register their process group in
  `crates/goat2-engine-api/src/owned_groups.rs`. `crates/goat2-host/src/server/group_feed.rs` writes them into
  `host.json` `engineGroups` beside the engine sessions, so the app SIGKILLs them right after a host it had to SIGKILL
  (identity checked) and the next host start kills leftovers (`kill_leftovers`). Registered: the shared phone daemon
  and the speech engine. Host-core is unchanged (ratchet headroom 12 lines).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p4-f2-fuses-asar-orphan-quit` | P4-F2-B1-Fuses | B1 proof, macOS fuse/ASAR verification, build gates, A9 groups | see PR (2026-12-10) |

## Verification Proofs
- Observed now, `node scripts/prove-electron-fuses.ts --electron-app <Electron 45.5.0.app> --work <scratch>`: 11/11
  cases pass. Release policy: the app starts from `app.asar`; helper launch runs as Node; `NODE_OPTIONS=--require`
  and `--inspect=0` are ignored; a swapped `app.asar` (SIGTRAP), a changed payload (exit 1) and a loose
  `Resources/app` (exit 1) are refused. RunAsNode off: the helper launch starts the app. Controls on an unfused copy:
  the injection runs, the inspector opens, the swapped archive runs.
- Red before, green after (observed now): the macOS verifier accepted a DMG/ZIP app with stock fuses and a stale
  integrity hash (`scripts/release/verify-release-artifacts.test.ts`, "Missing expected rejection"); the build harness
  went on to `pnpm install` for Nightly/Stable with the inspector and for RunAsNode=0
  (`scripts/test-dev-app-signing-preflight.sh`); the phone daemon and speech engine groups were never recorded
  (`native_daemon_tests.rs` `supervisor_records_the_daemon_group_while_it_runs`, `speech/tests.rs`
  `helper_round_trip_retries_cpu_and_cancels`).
- `node --test scripts/release/*.test.ts scripts/verify-electron-fuses.test.ts`: 161 pass, 0 fail, 8 skipped
  (platform cases).
- `scripts/test-dev-app-signing-preflight.sh`: every new case passes; the 2 failures there (gh on PATH, key source
  line) fail the same way on the baseline on this Mac.
- `cargo test -p goat2-engine-api`, `-p goat2-host-speech`: all pass. `-p goat2-host-device`: 293 pass, 3 fail, the
  same 3 fail alone on the baseline on this Mac (`erase_and_shutdown_reject_bulk_simctl_selectors_and_undiscovered_uuids`,
  `physical_tap_uses_contact_id_1_dwells_and_lifts_even_on_caller_cancel`, `native_mutations_wait_for_an_unsettled_begin`).

## Open Gaps
- B1 itself: RunAsNode can only go off after a separate Node runtime ships or the helpers move under Electron main
  (`docs/backlog/P2.md`).
- A9: an owned host that neither answers the stop request nor exits when its stdin closes is left running on purpose
  (`hostSupervisor.ts` `#decideEnd`: a hung owned host cannot be told from a detached one), and its children with it.
- A9: the host's graceful shutdown is not bounded under the app's grace (sequential speech, Pen, computer use stops).
  Children now recorded are ended after a SIGKILL; forge and browser helpers and the screen cell still rely on their
  own stdin EOF exit (bounded), and grandchildren that leave their group are not covered.
- Windows: job objects already end the trees there; the new record is Unix only.
