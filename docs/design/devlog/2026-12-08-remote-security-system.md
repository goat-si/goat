# Remote Settings > Security & System over Pen 2

## Goal

Owner direction (coordinator page split): Settings > Security & System works for any machine of the mesh from the
home window. The page had no machine selector: its Secrets tab always managed the connected host's vault.

## Design

- Contracts: `list_secrets`, `create_secret`, `rotate_secret` and `revoke_secret` gain a closed optional `machine`;
  `host_status.remoteSecrets`.
- Capability `ui_remote_settings.secrets/1`, `RemoteMachineSurface::Secrets`, `remote_outdated` before send.
- Owner: the frames run through `PeerRpcBody::UiSettings` as the person's own commands (`ManageSettings` plus
  `ControlThreads`: the vault's values reach agents' runs there). A value typed at home crosses Pen 2 once and is
  stored only in the owner's vault; replies are metadata only and pass the peer filter. Secret commands skip the
  request-key store on every host (a raw value is never cached), so a retried create answers `already_exists`.
  Phones: every secret frame is already `LocalUiOnly`.
- Web: the page is machine-scoped. For another machine the Secrets tab runs through a machine-scoped client (secret
  commands carry the machine, anything else is refused at home) with a note that values are stored there only.
  OS permissions points to Settings > Computer use, which already shows that machine's permissions (#4404); granting
  one needs a person at that machine's screen, where the OS asks. Developer and About describe this window and this
  app; for another machine they say so and point to Fleet for its version and updates. While the chosen machine
  resolves nothing runs on this machine in its place; an older home host or an offline machine shows a notice.

## Review

Terra xhigh round 1: P1, with the home host's scoping capability still unknown the page defaulted to this machine and could mount
the local vault before the selection settled; the Secrets tab now waits for the scope. P2, remote create and rotate
forms now clear the typed value after a failed send. Round 2: APPROVE.

## Check

- `cargo test -p goat2-host --test remote_secrets`: 5 passed (create, list, rotate, revoke from A land in B's vault
  only; typed values never in a reply to A nor in A's data folder; a retried create answers `already_exists`;
  without `ControlThreads` or `ManageSettings` refused; roles refused; `LocalUiOnly`; older owner
  `remote_outdated`).
- `apps/web` `SecuritySystemRemote.test.tsx`: 3 passed, red on base.
