# Remote MCP server add and edit over Pen 2 (gap after #4369)

## Goal

Owner direction 2026-12-07 (coordinator thread): everything in Settings works from the home window for any machine of
the mesh. #4369 (`459e372cff`) shipped Settings > Skills & MCP for another machine with on/off, dropped keys and
removal only; adding a server or changing its command, arguments, URL or secret values stayed on that machine. The
owner's credential rule is that a value a person types for the owning machine may cross Pen 2 once (end-to-end
encrypted between paired machines) if it is written only into the owner's store, never logged, never kept at home and
never echoed or read back. This slice adds that.

Baseline: origin/goat2 `9670363a95`.

## Design

- Contracts: optional closed `machine` on `upsert_mcp_server`; `host_status.remoteMcpEdit`.
- Mesh capability `ui_remote_settings.mcp_edit/1` (`crates/goat2-host-peer/src/peer.rs`); the home host sends a
  machine-scoped upsert only to a peer that advertises it together with `ui_remote_settings.skills_mcp/1`, else
  `remote_outdated` before sending (`RemoteMachineSurface::McpEdit`, `crates/goat2-host-core/src/mcp/remote_dispatch.rs`).
- Same route and trust as #4369: `PeerRpcBody::UiSettings`, `ManageSettings` (workers, voters and phones refused),
  closed peer allowlist (`crates/goat2-host-peer/src/remote_settings.rs`), never two hops, phone frames stay
  `LocalUiOnly`. A peer deserializer error never quotes the frame (env and headers carry secrets).
- Owner side (`crates/goat2-host-core/src/ws/remote_settings.rs`): request keys of MCP and skill writes are scoped by
  the Pen-proved sender with the host salt (as provider steps). The reply is the saved server through
  `PeerSecretFilter` (secrets as set or not set, strings redacted). The home window only ever saw a filtered copy, so
  an unchanged redacted command, argument or URL takes the stored value back, a secret-named key it never saw is kept,
  and a field that still carries a redaction mark after an edit is refused ("type it again in full").
- Web: `remoteMcpEdit` capability (client gate and `useHostCapability`); Add server and the full dialog are open for
  another machine with a "Saved on {host}" note; a full edit sends `upsert_mcp_server` with `machine`, a toggle or a
  dropped key still sends `patch_mcp_server`. The request slot name never holds server text.

## Check

- `cargo test -p goat2-host --test remote_skills_mcp`: 5 passed. Two hosts over loopback Pen 2: a server typed on A
  (env and header secret values) is stored on B, the values appear in B's data dir and in no file of A's data dir, and
  no reply to A contains them; workers, voters and phones are refused; an owner without the capability answers
  `remote_outdated` and nothing is kept at home.
- `cargo test -p goat2-host-core --lib remote_settings`: 7 passed, including
  `peer_mcp_upsert_keeps_what_the_sender_saw_redacted_and_echoes_no_secret`.
- `pnpm exec vitest run src/v1/seam/goat2/skillsMcpRemote.test.tsx` (apps/web): 4 passed; the new screen test fails on
  base (no Add server for another machine).
