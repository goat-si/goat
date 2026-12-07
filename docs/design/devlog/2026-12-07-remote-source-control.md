# Remote Settings > Source Control over Pen 2

## Goal

Owner direction (coordinator page split, 2026-12-07): Settings > Source Control works for any machine of the mesh
from the home window. On another machine the page showed "Git CLI detection runs directly on {target}" and the
GitHub App card "GitHub App sign-in is kept on each machine. Open Settings on {target} to sign in there." The
personal-token row is the forge desk's slice and is left alone.

Baseline: origin/goat2 `ac7deec638`.

## Design

Same pattern as #4369 (Skills & MCP) and #4375 (Storage):

- Contracts: `forge_github_app` gains a closed optional `machine`; `forge_providers` already had one (a
  thread's panel read); with `machine` and no `threadId` it is a settings frame. `host_status.remoteSourceControl`.
- Capability `ui_remote_settings.source_control/1`: the home host sends them only to an owner advertising it,
  else `remote_outdated` before sending (`RemoteMachineSurface::SourceControl`).
- Route `PeerRpcBody::UiSettings`, `ManageSettings` (workers, voters, phones refused), closed allowlist, never two hops.
  A probe naming a thread or folder is refused at home and on the owner. Phone frames are `LocalUiOnly`
  (a thread's forge check on another machine stays a panel read).
- Owner: `forge_providers` runs as its own probe (no thread or folder of the sender); `forge_github_app`
  runs the device flow, keeps the token in its own credential store, and answers states, accounts, the user
  code and verification URL; every reply string passes the peer secret filter. `forge_github_app` request
  keys are scoped per sending machine.
- Web: `remoteSourceControl` client gate and capability; the page and the GitHub App card target the selected
  machine (card keyed per machine); the verification link opens in the home browser.

## Check

- `cargo test -p goat2-host --test remote_source_control`: 4 passed. Two hosts over loopback Pen 2, Mac B with a
  GitHub App against a loopback fake GitHub and a forge service whose gh is signed in as an account Mac A
  lacks: status, start (user code, no device code), sign-in completes on Mac B, no token, refresh token or
  device code in any reply or any file of Mac A's data dir, Mac B reports signed in, sign-out; Mac B's CLI
  account shows from Mac A; a folder-scoped probe is refused; workers, voters and phones refused;
  `LocalUiOnly` on a phone socket; an owner without the capability answers `remote_outdated`.
- `apps/web` `SourceControlRemote.test.tsx`: 2 passed, both red on base.
