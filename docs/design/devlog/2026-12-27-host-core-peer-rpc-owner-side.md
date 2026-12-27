# host-core: the owner side of peer RPC moves up

- Date: 2026-12-27. Base: `c1a0d191f8`. Pattern: [ADR host-core upward split](../adr-host-core-upward-mcp-bot-split.md) S2.
- Goal: give `host-core-src-lines` real headroom with no behaviour change, no new crate and no new external dependency.

## Why this cut

The ADR kept `mcp::remote_dispatch` in core because the UI, the actor and the bots call it. That holds for the state, the
watchers and the calls to other machines. The other half answers an authenticated peer's RPC on this machine, and core
entered it at two places only: `WsHost::handle_peer_rpc` and `handle_peer_rpc_with_access`.

## Moved to `crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch/`

| Files | From |
|---|---|
| `peer_entry`, `peer_dispatch`, `peer_auth`, `peer_launch`, `peer_send`, `peer_thread_ops`, `deliver_report`, `board_rpc`, `remote_queue`, `remote_surface`, `remote_diagnostics` | the same names in host-core |
| `artifact_transfer_owner` | `mcp/artifact_transfer_owner.rs` |
| `peer_ui_owner` (new) | the owner half of `peer_ui.rs`, `ui_asset_open` and `ui_asset_read`, `ui_artifact_read` |
| `decisions_owner` (new) | the owner half of `decisions.rs` |

## How core reaches it

`PeerToolSurface` (`core/peer_tools.rs`) gains `peer_rpc`. `McpDispatch` implements it. A host opened without the surface
answers `unavailable`, as its MCP tools already did. `goat2-host`'s server installs it on every host.

## Decisions

- `PEER_WORKSPACE_BINDING` stays one task-local in core, because `check_peer_workspace_binding` and
  `check_peer_restore_project` read it there.
- The private fields of `RemoteDispatchService` stay private: `ui_receipts_unreadable`, `organize_receipts_writable` and
  `artifact_sessions` answer what the moved handlers read.
- In goat2-host-mcp-dispatch `crate::control` and `crate::worktree` name the runtime crates. The four calls that went through
  core's ports (`apply_peer_drain_action`, `drain_registry_for_host`, `runtime_unavailable`,
  `validate_peer_restore_workspace`) name `goat2_host_core` explicitly, so they take the same route as before.
- Core items the moved code calls became `pub`. No field of `Inner` did.
