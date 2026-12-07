# Remote Settings > Computer use over Pen 2

## Goal

Owner direction (coordinator page split): Settings > Computer use works for any machine of the mesh from the
home window. On another machine the page showed "Helper diagnostics, OS permissions, and per-thread Allowed Apps
are managed directly on {target}".

Baseline: origin/goat2 `b8e877235e` (after #4396 Source Control).

## Design

- Contracts: `computer_use_permissions`, `list_computer_use_apps` and `revoke_computer_use_app` gain a closed
  optional `machine`; `host_status.remoteComputerUse`.
- Capability `ui_remote_settings.computer_use/1`, `RemoteMachineSurface::ComputerUse`, `remote_outdated` before send.
- Route `PeerRpcBody::UiSettings` (`ManageSettings`; workers, voters, phones refused; never two hops). The apps
  list and revoke act on the owner's threads, so the owner also requires `ControlThreads`. Phone frames are
  `LocalUiOnly`. Revoke and list request keys are scoped per sending machine. Replies pass the peer filter.
- Web: the permissions poll, helper and readiness cards and the allowed-apps card target the selected machine;
  the desktop bridge (System Settings, permission guide, Reveal helper) is never used for another machine, and
  a note says permissions are granted on that machine itself.

## What stays at that machine's screen, and why

Granting OS permissions (macOS privacy prompts and System Settings panes, Accessibility, Screen Recording, Input
Monitoring; the Windows and Linux equivalents) and revealing the helper in the file manager are OS dialogs on
that machine. The OS only accepts them from a person at its own screen; the home window shows the state and says
where to grant them. Remote control of that screen through Live View is the separate path that makes it possible
from home.

## Check

- `cargo test -p goat2-host --test remote_computer_use`: 4 passed (Mac B's permissions with computer use off there
  and on here; list and revoke on Mac B's thread with a desk, the same thread unknown at home; without
  `ControlThreads` the read stays and list/revoke are refused; roles refused; `LocalUiOnly`; older owner
  `remote_outdated`).
- `apps/web` `ComputerUseRemote.test.tsx`: 2 passed, red on base.
