# Linux pre-Nightly .3 real-binary E2E pass

## Goal
Catch any Linux-only regression before Nightly .3 by running the real `goat2-host` and `goat2-pen` on Ubuntu
(x86_64) at `origin/goat2` `fff2ea7890`, which holds #4789, #4791, #4793, #4796, #4805 and #4812.

## Setup
- `goat2-pen` built by `scripts/release/build-pen.sh` (release channel) into `target/debug` beside
  `goat2-host`, so the supervisor runs it (`pen_links/transport.rs` `pen_binary`: beside the host first).
- Every run: `env -i` with a scratch `HOME` and `GOAT2_DATA_DIR` under `~/.cache/goat2/scratch/<lane>`,
  `GOAT2_HOST_PORT=0`, no `XDG_RUNTIME_DIR`/session bus (no test or host can reach the user's systemd manager).
  Processes stopped by their own PID; the machine's live host and Pen were never touched.
- `goat2-host serve` (service owner). A plain `goat2-host` is app owned and exits when stdin closes
  (`goat2-host-service/src/config.rs`), so a background run with stdin on /dev/null stops at once: expected.

## Results
| Area | Check | Result |
|---|---|---|
| #4812 Pen | `go test ./... -count=1` in `pen/` | all packages ok |
| #4812 Pen | fresh `GOAT2_PEN_HOME`, `up --foreground --service --zero-relay-anonymous` | no env: `relay:""`; `GOAT2_PEN_DEFAULT_RELAYS=1`: the 3 channel relays, `uplink anonymous` |
| #4812 Pen | `relay rm` of all 3 on the running node, restart with the variable | `relaysOff:true`, no re-seed; `relay add` clears it |
| #4812 host | `goat2-host serve` on an empty data dir | supervised `goat2-pen` is its child, has the variable, `pen/config.json` seeded |
| #4812 host | `goat2 connect invite --phone` while anonymous | `status: ok`, single-use phone invite, no NoPath; uplinks go `anonymous` -> `connecting` |
| #4812 host | `relay rm` x3, host stop, host start | `relaysOff` kept, no relays |
| #4791 lifecycle | `goat2-host stop` and SIGTERM | exit 0 both; every descendant (pen, threads, curl) gone 1 s later |
| #4805 CUA | WS `subscribe_host_status` + `list_desktop_apps` on the real host | `desktopApps: true`, platform linux, 44 apps, all ids absolute programs, 67 ms; GNOME Settings left out (protected) |
| #4789/#4796 runtimes | WS `fleet_update_check {includeRuntimes, force}` | agy, claude, codex, opencode found with current and latest versions; OpenCodex from a distro package refused with a reason |
| Rust | `cargo test` goat2-host-service, -host-cli, fleet, -host-cua, -host-core, -host-mesh, mesh, -host-terminal, engine-acp, engine-api, -host-peer | 4468 passed, **1 failed** (below), 16 ignored |
| Rust | `cargo test -p goat2-host --no-fail-fast` | 1673 passed, **2 failed** (`forge_wiring`, below), 7 ignored; `pen_supervisor_default_relays` and `pen_supervisor_public` ok |
| #4805 CUA | `live_desktop_apps_listing_on_windows_and_linux` (ignored, run with `--ignored`) | ok on the live desktop |
| Packaging | `scripts/test-install-goat2-server.sh` | installer tests passed |
| Packaging | `node --test scripts/release/*.test.ts scripts/goat2-release.test.ts` | 154 pass, 0 fail, 5 skipped (4 need pwsh, 1 needs downloaded binaries) |
| Desktop | `apps/desktop` `pnpm test`, `typecheck`, `build` | 1269 pass, 0 fail, 5 skipped; typecheck and build exit 0 |

## Findings fixed here (P1 for the release gate)

### 1. PATHEXT test fixture is Windows-only
`runtime_install_windows_tests.rs` `powershell_first_pathext_is_refused_and_padded_path_entries_are_folders`
(#4814, `f04fd102e5`) failed on Linux, and would on macOS: `left: [.../a/codex.ps1] right: [.../a/codex.cmd]`.
It made the npm shim's target with `a.join(r"node_modules\@openai\codex\bin")`; off Windows that is one folder with
backslashes in its name, so `path_hits` (which reads the shim target with `/` and joins it) never found
`codex.exe`. The resolver is right; the fixture now joins one component at a time. Red at `fff2ea7890` and at
`4dec1ea490` (exit 101); after: `cargo test -p goat2-host-service` 606 passed, 0 failed; clippy `-D warnings`,
`cargo fmt --check`, `pnpm check:ratchets`, `check-discipline` clean. Without it the lane=full Linux Rust
shards are red and Nightly .3 cannot be cut.
Review: xai/grok-4.7 xhigh, one round, SHIP with no findings (same nested folder on Windows, resolver already
cross-platform, no other backslash join that makes a real folder in these crates or the two `windows_shim.rs`).

### 2. forge_wiring still expects link order after #4813
#4813 (`fff2ea7890`) lists a thread's `pullRequests` newest link first (`goat2-host-forge` `thread_pr.rs` reverses
the stored order) and updated the forge and host-core unit tests, but two WebSocket tests in
`crates/goat2-host/tests/forge_wiring.rs` kept link order: `wave_b3_multi_pr_thread_pull_request_and_git_status_over_ws`
(left 202, right 101) and `ws_link_and_unlink_thread_pull_request_roundtrip` (left 77, right 42, and 77's URL read
at index 1). They fail every run on every OS; PR fast CI only checks, so they were never run. The expectations now
follow the contract: `forge_wiring` 81 passed (79 + 2 failed before), the two tests 10 of 10 runs.

## Open (P2/P3, not fixed here)
- P2: Linux `@` picker running state (`goat2-host-cua/src/cua/desktop_apps/xdg.rs` `running_apps`) matches a
  process by its `exe` name and reads `comm` only when `exe` is unreadable, so an interpreted GUI app (a
  `#!/usr/bin/python3` program such as Software Updater: `exe` = python3) is never shown as running. It still
  lists and launches.
- P3: the first ~6 s after a cold start, `connect invite --phone` answers `not_available` ("Pen service is not
  running") while the host attaches to its Pen; it succeeds on retry.
- P3: an OpenCodex installed by a distro package is refused as "cannot tell how ... was installed"; naming the
  package manager would help.

NOT RUN: a real phone scanning the QR; the macOS and Windows host runs; Linux desktop installer packaging
(electron-builder AppImage/deb) and the release server archive build; the hc sidecar (no `hc` beside the debug
host); the full `cargo test --workspace`.

