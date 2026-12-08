## Summary

Settings > Security & System had no machine selector: its Secrets tab always managed the connected host's vault. With this change the page applies to one machine at a time. For another machine of the mesh, the Secrets tab lists that machine's secrets and creates, rotates and revokes them there. A value typed in the home window goes to that machine once and is stored only in its vault. It is never shown again and never kept at home.

The other tabs say where their answers live:

- **OS permissions** points to Settings > Computer use, which already shows that machine's permissions (#4404). Granting one needs a person at that machine's screen, where the OS asks.
- **Developer and About** describe this window and this app. For another machine they say so and point to Fleet for its version and updates.

Implementation:

- **Contracts:** `list_secrets`, `create_secret`, `rotate_secret` and `revoke_secret` gain a closed optional `machine`. Adds `host_status.remoteSecrets` and regenerated TS and schema. The existing call sites pass `machine: None`.
- **Capability `ui_remote_settings.secrets/1`:** the home host sends these frames only to an owner that advertises it. Older owners get `remote_outdated` before the value leaves.
- **Owner side:** the frames run through `PeerRpcBody::UiSettings` as the person's own commands, with request keys scoped per sending machine. Replies are metadata only and pass the peer secret filter.
- **Trust:** `ManageSettings` plus `ControlThreads`, because the vault's values reach agents' runs there. Phones already treat every secret frame as `LocalUiOnly`.
- **Retries:** secret commands skip the request-key store on every host, so a raw value is never cached. A retried create therefore answers `already_exists` instead of making a second secret.
- **Web:** for another machine the Secrets tab runs through a machine-scoped client. Secret commands carry the machine, and anything else is refused at home. While the chosen machine resolves, nothing runs on this machine in its place. The OS passkeys card (this computer's authenticator) is hidden for another machine's vault. An older home host or an offline machine shows a notice in all nine languages. `remoteSecrets` is read through the shared `extractRemoteHostCapabilities` (`packages/goat2-client`).

## Verification

- `cargo test -p goat2-host --test remote_secrets`: 5 passed, two hosts over loopback Pen 2.
  - A create, list, rotate and revoke from A land in B's vault only.
  - Neither typed value appears in any reply to A or anywhere in A's data folder.
  - A retried create answers `already_exists`.
  - Without `ControlThreads` or `ManageSettings`, the frames are refused.
  - Workers, voters and phones are refused, and the frames are `LocalUiOnly` on a phone socket. An owner without the capability answers `remote_outdated`.
- `goat2-contracts`, `goat2-host-peer`, `goat2-host-core --lib remote` and `secret`, `command_value_stays_small`, `goat2-host-ws`, and `goat2-host` `remote_bots`, `remote_memory`, `remote_settings` and `admission`: pass. `cargo clippy ... --all-targets -- -D warnings` is clean.
- `apps/web` `src/settings src/host src/providers`: pass. `SecuritySystemRemote.test.tsx` (3) is red on base, where the page manages this machine's vault for any selection.
- `pnpm -r typecheck` and `pnpm check:ratchets` pass.
- **Local Terra xhigh review:**
  - Round 1 found a P1: while the home host had not yet said whether it scopes Settings, the page defaulted to this machine and could mount the local vault before the real selection settled. Now the Secrets tab renders nothing until the scope resolves.
  - Its P2 is fixed too: in remote mode the create and rotate forms clear the typed value after any failed send.
  - Round 2: APPROVE.

NOT RUN: a live two-machine run in the packaged app; the full workspace suite.
