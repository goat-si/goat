# Remote Settings > Devices over Pen 2

## Goal

Owner direction (coordinator page split): Settings > Devices works for any machine of the mesh from the home
window. On another machine the page said "Device support on {machine} is set in GOAT on that machine. Changing it
from here isn't available yet."

Baseline: origin/goat2 `9dbed6121c` (after #4404 Computer use).

## Design

The local page talks to its host's device service over HTTP (`/api/device/*` plus an SSE stream). For another
machine:

- Contracts: `device_settings` with `request` (`state`, `list` with retry/tool update, `configure`,
  `physicalIosList`, `physicalIosControlMode`) and a closed `machine`; answer `deviceSettings` (the route's JSON);
  `host_status.remoteDevices`. A reserved read: every step reruns (each is a read or sets a value).
- Capability `ui_remote_settings.devices/1`, `RemoteMachineSurface::Devices`, `remote_outdated` before send.
- Owner: the same `DeviceService` calls as the routes (`crates/goat2-host-core/src/core/commands/device_settings.rs`,
  physical iOS through `resolve_physical_ios` with the proxy's policy recording,
  `crates/goat2-host-device/src/device/settings_remote.rs`). `ManageSettings`; setup changes (configure, tool
  update, control mode) also need `ControlThreads` because they change what agents may control there.
  Phones: `LocalUiOnly`. Replies pass the peer filter.
- Web: `DeviceSettingsControls` reads through a source: this machine's HTTP atoms, or another machine's
  `device_settings` (state polled every 5 s while visible, no event stream crosses Pen 2).

## What stays at that machine, and why

Connecting or pairing a device needs the device at that machine (USB cable, the phone's trust prompt, Wi-Fi
pairing next to it) and tool installs can raise that machine's OS prompts. The page hides Connect and tool updates
for another machine and says where they happen.

## Check

- `cargo test -p goat2-host --test remote_devices`: 4 passed (configure from A lands in B's device service, A's is
  unchanged; without `ControlThreads` reads stay and setup changes are refused; roles refused; `LocalUiOnly`;
  older owner `remote_outdated`).
- `apps/web` `devicesSettingsPage.test.tsx`: 18 passed; the new remote test is red on base.
