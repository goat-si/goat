## Summary

Settings > Skills & MCP for another machine (#4369) could turn a server on or off, drop stored keys and remove it, but **Add server** was hidden and the dialog locked the command, arguments, URL and secret fields with "change them in GOAT on {host}". With this change the home window adds and edits whole MCP servers on the selected machine: the owner runs the save, stores the secret values in its own store, and answers with the saved server where secrets show only as set or not set.

- **Contracts:** optional closed `machine` on `upsert_mcp_server`; `host_status.remoteMcpEdit`; regenerated TS and schema.
- **Capability `ui_remote_settings.mcp_edit/1`:** the home host sends a machine-scoped upsert only to an owner advertising it alongside `ui_remote_settings.skills_mcp/1`. Older owners get `remote_outdated` before anything is sent.
- **Trust and routing:** same as #4369 (`PeerRpcBody::UiSettings`, `ManageSettings`; workers, voters and phones refused; never two hops; phone frames stay `LocalUiOnly`). The closed peer allowlist gains `upsert_mcp_server`. A malformed peer frame is refused without quoting it, because env and headers carry secrets. The local `local_only` refusal for a machine-scoped upsert is removed.
- **Owner side:**
  - MCP and skill write request keys are scoped per Pen-proved sender with the host salt, the same scheme as provider steps.
  - The reply goes through `PeerSecretFilter`.
  - The home window only saw a filtered copy, so an unchanged redacted command, argument or URL takes the stored value back, and a secret-named key it never saw is kept.
  - A field that still carries a redaction mark after an edit is refused with "type it again in full", so a placeholder is never stored.
- **Web:** `remoteMcpEdit` client gate and capability hook. Add server and the full dialog open for another machine with a "Saved on {host}" note (9 locales). A full edit sends `upsert_mcp_server` with `machine`; toggles and dropped keys still send `patch_mcp_server`. The request slot name never holds server text, and nothing typed is kept in page state after the dialog closes.

Credential rule (owner, 2026-12-07): a value typed at home for the owning machine crosses Pen 2 once, end-to-end encrypted. It is written only into the owner's store and is never logged, kept at home, echoed or read back.

## Verification

- `cargo test -p goat2-host --test remote_skills_mcp`: 5 passed. Two hosts over loopback Pen 2:
  - A server typed on A, with env and header secret values, is stored on B. The values appear in B's data dir and in no file of A's data dir, and no reply to A contains them.
  - Workers, voters and phones are refused, and the frame is `LocalUiOnly` on a phone socket.
  - An owner without the capability answers `remote_outdated`, and nothing is kept at home.
- `cargo test -p goat2-host-core --lib remote_settings`: 7 passed, including `peer_mcp_upsert_keeps_what_the_sender_saw_redacted_and_echoes_no_secret`.
- `cargo test -p goat2-host-peer --lib`: passed (allowlist decode, routing by machine, refusal of a frame that names a machine, malformed frame not quoted).
- `cargo test -p goat2-contracts --test generated`: no drift.
- `cargo clippy -p goat2-host-core -p goat2-host-ws -p goat2-host-peer -p goat2-contracts -p goat2-host-ports -p goat2-host-cli -p goat2-host --all-targets -- -D warnings`: clean. `cargo test -p goat2-host-ws -p goat2-host-cli`: passed.
- `apps/web`: `vitest run skillsMcpRemote.test.tsx skillsMcpSettings.test.tsx seamContracts.test.ts SettingsScope.pages.test.tsx`: 28 passed. The new screen test fails on base (no Add server for another machine) and passes after.
- `pnpm -r typecheck`, `pnpm check:ratchets`: pass.
- Local review by Codex gpt-6.1-terra xhigh: APPROVE, no P0/P1. Two P2s to fix forward: the restore step reads the stored server before the MCP store lock and before dedupe, so a concurrent owner-side edit can race a remote save, and a retry after an intervening change can conflict instead of replaying.

NOT RUN: a live two-machine run in the packaged app; the full workspace suite.

## Checklist

- [x] Phones stay `LocalUiOnly`; older owners get `remote_outdated`
- [x] No secret in replies, feeds, logs or the home store (two-host test)
- [x] Devlog: `docs/design/devlog/2026-12-07-remote-mcp-edit.md`; audit row updated in `docs/design/remote-machine-blocks.md`
