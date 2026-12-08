## Summary

On Settings > Devices with another machine selected, the page used to say "Device support on {machine} is set in GOAT on that machine. Changing it from here isn't available yet." With this change the home window reads and changes that machine's device setup: device support, simulator and emulator refresh, agent device access, blocking sensitive apps, per-project agent access, and the physical iPhone list with its agent-control switch. That machine's device service does the work. Connecting or pairing a device needs the device at that machine (USB cable, the phone's trust prompt, Wi-Fi pairing next to it), and tool installs can raise that machine's OS prompts. The page hides Connect and tool updates for another machine and says where they happen.

- **Contracts:** new `device_settings` frame carrying a `request` (`state`, `list` with retry and tool update, `configure`, `physicalIosList`, `physicalIosControlMode`) and a closed `machine`.
  - The answer is `deviceSettings`, the same JSON as the local `/api/device/*` route of that name.
  - Adds `host_status.remoteDevices` and a round-trip fixture; the TS and schema are regenerated.
- **Capability `ui_remote_settings.devices/1`:** the home host sends the frame only to an owner that advertises it. Older owners get `remote_outdated` before anything is sent.
- **Owner side:** it makes the same `DeviceService` calls as the routes. Physical iOS goes through `resolve_physical_ios` and records policy the same way the proxy does.
  - Reads rerun on a repeat. Setup changes (configure, tool update, retrying a device host, a physical device's control) are keyed writes, so a late repeat replays its first answer and never undoes a later change.
  - Disabling device support revokes media and input tickets through the existing `stop_media` watcher.
- **Trust:** `ManageSettings` for everything. Setup changes also need `ControlThreads`, because they change what agents may control there. Phones get `LocalUiOnly`, and replies pass the peer secret filter.
- **Web:** `DeviceSettingsControls` reads through a source: this machine's HTTP atoms, or another machine's `device_settings`. The remote state is read every 5 s while the page is visible, because no event stream crosses Pen 2. The DevicesSettingsPage target carries the machine.

## Verification

- `cargo test -p goat2-host --test remote_devices`: 4 passed, two hosts over loopback Pen 2.
  - A configure from A lands in B's device service, and A's own service is unchanged.
  - A late repeat of the first configure key replays its answer and doesn't undo a later change.
  - Without `ControlThreads`, reads still work but setup changes are refused.
  - Workers, voters and phones are refused, and the frame is `LocalUiOnly` on a phone socket. An owner without the capability answers `remote_outdated`.
- `remote_computer_use`, `remote_source_control`, `remote_skills_mcp`, `admission`, `goat2-host-peer --lib`, `goat2-host-ws --lib`, `goat2-host-core --lib remote_settings`, `goat2-host-device --lib`, and `goat2-contracts` (round trip plus drift): pass.
- `cargo clippy ... --all-targets -- -D warnings` on the touched crates: clean.
- `apps/web`: `devicesSettingsPage.test.tsx` 18 passed; the new remote test is red on base. The device, Computer use and Source Control remote suites pass (102). `pnpm -r typecheck` and `pnpm check:ratchets` pass.
- **Local Terra xhigh review:**
  - Round 1, P1: setup changes reran on a repeat and could undo a later revocation. Fixed by making them keyed writes. Its P2 (retry was classified as a read) is also fixed.
  - Round 2: APPROVE.

NOT RUN: a live two-machine run in the packaged app with real simulators or phones; the full workspace suite.
