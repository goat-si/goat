# Host-B27: closed tabs, devices and windows leave every client

## Goal
A browser tab, device or app window that is closed or gone stops showing as open on every client, and a paired phone can
remove a device from a thread.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `79e44965b74d23183aed5ed699b0cb388d28aed4` (2026-12-23). Input: the closed-tab audit (Host H1,
H2, H3) and the chips and terminal-close audit (section 2.1, section 3 step 2).

- Observed: a desktop that came back never told the host which tabs it still had, so tabs closed meanwhile stayed listed.
  Headless tabs were not in the list at all.
- Observed: a device session stayed open after its simulator, emulator or phone was gone.
- Observed: a closed Computer Use window kept its place, so the next open window was not shown. A minimized window was
  reported as closed.
- Observed: a relayed `terminal_close` of a terminal already gone failed, while the direct one succeeded.

## Decisions
- (owner) A paired phone may remove a device from a thread: `POST /api/device/close` for one thread and one local device. A
  shutdown is refused.
- (coordinator) `goat2-client-core` gets one change, a `..` in `ingest/parser.rs`, so it compiles with `tabsComplete`.
- (lane) A desktop lists its tabs with two attach capabilities, `tab_list` and `tabs_listed`. A desktop without them behaves
  as before.
- (lane) `tabsComplete` covers the desktop and the headless browser only. Tabs an agent opens in the person's own Chrome are
  never in the replay, so a client must not remove those because of it.
- (lane) A `tab_closed` refusal is checked with `ListTabs` first. A page missing for a moment stays listed.
- (lane, review round 1) A simulator's sessions end after one complete listing. An emulator needs two, at least 3 s apart, and
  stays while adb names it in any state: during `adb reboot` the hub lists a running emulator as stopped. Phones also need two.
- (lane) The relayed close of a missing terminal sends no close. Terminal ids count up, so the id could soon belong to another
  thread.
- (lane) Two files outside the listed paths changed because the work needs them: `crates/goat2-host-ws/src/ws/conn_support.rs`
  (reads the attach capabilities) and `crates/goat2-host-ws/src/ws_remote/remote_panel/mod.rs` (calls the close check).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_host_b27_closed_tab_device_cua` | Host-B27 | Code and tests | `10a5c9e07293594f00b027f97e08d75aed17b6bb` (2026-12-23), then this entry |

## Verification Proofs
Run on `10a5c9e072` on Linux with `-j 1`, unless a line says otherwise.

| Check | Result |
|---|---|
| `cargo clippy --all-targets -- -D warnings` on contracts, client-core and the five host crates | exit 0 |
| `cargo fmt --all --check`, `scripts/check-discipline.ts` | clean |
| `cargo test --lib`: host-cua / host-device / host-ports / host-ws | 1072 / 398 / 593 / 666 passed, 0 failed |
| `cargo test -p goat2-host-screen --lib` | 1003 passed, 0 failed |
| `cargo test -p goat2-contracts --test generated --test browser_tab_owner` | 13 passed, 0 failed |
| `cargo test -p goat2-host --test remote_panels` | 35 passed, 0 failed |
| `cargo check -p goat2-client-ffi` | exit 0 |
| Desktop `node --test` on `src/screen` and `src/preview/automation`, and the desktop typecheck (desktop files unchanged since) | 521 passed, exit 0 |

Red first: these tests failed before their fix.
- Browser list: 13 in `goat2-host-screen`, 1 over the socket in `goat2-host-ws`, 4 of 5 in `ScreenRelayTabList.test.ts` (the
  fifth proves that an older host is unaffected).
- Devices: 7 for ended sessions, 4 for the phone route, 6 for the review fixes. The existing AND-19 test is as on the baseline.
- Computer Use: 3. Relayed terminal close: 1.

Every changed Rust production file is at most 1,000 lines (largest: `driver_source.rs`, 997).

Independent review (Claude Opus 5.6, high), two rounds. Round 1 found one P1 (a rebooting emulator lost its sessions) and one
P2 (two refreshes in one moment counted as two absences). Both are fixed. Round 2 on `10a5c9e072`: PASS, 0 P0, 0 P1. It found
no way past the phone close boundary.

Red on the baseline, not from this branch:
- `pnpm check:ratchets` fails on 10 unwired exports in `packages/goat2-client` (221 against 211). This branch does not touch it.
- Two `goat2-client-core` tests fail (666 pass) because the crate does not know `offload_thread`, added in #7075.
- `cross_origin_frames_in_the_pages_process_work_the_same` overflows the 2 MB test stack when `goat2-host-screen` is built
  together with other host crates (`serde_json/preserve_order`). It overflows on baseline sources with that feature too. Alone,
  the crate passes.

NOT RUN: real simulators, emulators, phones, macOS capture or a packaged app. The workspace-wide suite and CI were not run.

## Blockers & Next Steps
Follow-ups, all P3:
- `service_absence.rs`: an adb probe that timed out reads as "adb lists nothing". Two in a row while an emulator reboots could
  still end its sessions. Return "unknown" and skip the count.
- `service_absence.rs`: drop a device's absence count when its sessions end. A device reopened before the next pass can
  otherwise end after one absence.
- `service_absence.rs`: while adb cannot be reached and an emulator session is open, every 6 s check runs a full listing.
- `thread_feed.rs`: test the drain with a queued open record and with a lagged receiver.
- Web, iOS and Android still have to use `tabsComplete` and the phone route.
