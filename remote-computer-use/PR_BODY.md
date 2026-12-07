## Summary

On Settings > Computer use with another machine selected, everything below the cursor settings used to be a single notice: "Helper diagnostics, OS permissions, and per-thread Allowed Apps are managed directly on {target}." With this change the home window reads that machine's permissions, helper and readiness, and lists and revokes always-allowed apps on that machine's threads. Granting OS permissions stays at that machine's screen, because the OS only accepts those prompts from a person there; the page now says so. The local desktop bridge actions are disabled for another machine: System Settings, the permission guide and Reveal helper.

- **Contracts:** `computer_use_permissions`, `list_computer_use_apps` and `revoke_computer_use_app` gain a closed optional `machine`. Adds `host_status.remoteComputerUse`, and the TS and schema are regenerated.
- **Capability `ui_remote_settings.computer_use/1`:** the home host sends these frames only to an owner that advertises it. Older owners get `remote_outdated` before anything is sent.
- **Trust and routing:** same pattern as #4369, #4375 and #4396: `PeerRpcBody::UiSettings`, `ManageSettings`, a closed allowlist, and never two hops. Workers, voters and phones are refused.
  - The apps list and revoke act on the owner's threads, so the owner also requires `ControlThreads` for them, the same trust as starting a thread there.
  - Phone frames are `LocalUiOnly`.
  - List and revoke request keys are scoped per sending machine, and replies pass the peer secret filter.
- **Web:** the permissions poll, the helper and readiness cards, and the allowed-apps card target the selected machine. The allowed-apps card lists that machine's threads and is keyed per machine.

## Verification

- `cargo test -p goat2-host --test remote_computer_use`: 4 passed, two hosts over loopback Pen 2.
  - Permissions: Mac A reads Mac B's permissions; computer use is off on B and on at home, and A sees B's value.
  - Apps: list and revoke run on Mac B's thread (B has a computer-use desk). The same thread id is unknown at home.
  - Trust: without `ControlThreads` the permissions read still works, but list and revoke are refused. Workers, voters and phones are refused, and the frames are `LocalUiOnly` on a phone socket.
  - An owner without the capability answers `remote_outdated`.
- `remote_source_control`, `remote_skills_mcp`, `admission`, `goat2-host-peer --lib` (43), `goat2-host-ws --lib` (264), `goat2-host-core --lib remote_settings` (9), `goat2-contracts` (drift clean): pass. `cargo clippy ... --all-targets -- -D warnings` on the touched crates: clean.
- `apps/web`: `ComputerUseRemote.test.tsx` 2 passed, both red on base. The other `ComputerUse*`, `SourceControlRemote` and `SettingsScope.pages` tests pass (43). `pnpm -r typecheck` and `pnpm check:ratchets` pass.
- Local Terra xhigh review: APPROVE, no findings.

NOT RUN: a live two-machine run in the packaged app; the full workspace suite.
