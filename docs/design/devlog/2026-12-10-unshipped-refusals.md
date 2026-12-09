# 2026-12-10 Unshipped refusals (Track C-3)

Base `19bec1be90f` (origin/goat2). Branch `goat/00f33dbd`.

## Audit of the C-3 brief

- Remote `host.diagnostics`, `task.cancel` and `thread.search` over Pen 2 already landed in `7fc45fb11ca` (#4621):
  `core/mcp_ops/attachments_requests.rs` calls `host_diagnostics_remote`, `core/mcp_ops/decisions_tasks.rs` calls
  `task_cancel_remote`, `core/mcp_ops/thread_search.rs` calls `search_peer_threads`. No stub is left for these three.
- `DefaultRemoteUpdateExecutor` and `crates/goat2-host-mesh/src/remote_update_dispatch.rs` were removed in the same
  commit (the `remote_update.*` tools always refused; fleet updates stay on `fleet_update_apply`). Nothing to bridge.
- Every remaining "not available yet" refusal in production Rust is still reachable (see
  [2026-12-09-unwired-stub-placeholders](./2026-12-09-unwired-stub-placeholders.md)). None is dead, so the
  `unwired-stub-placeholders` ceiling cannot honestly drop in this slice.

## Change

- `crates/goat2-host-ports/src/unshipped.rs`: `Unshipped` holds each refusal text once (11 variants, texts
  byte-identical to before; the remote schedule precheck keeps its short `freshSession is not available yet` as
  `FreshSessionRemote`). `surface()` / `surface_error()` build the MCP envelope (`unavailable`, `not_available`,
  not retryable); command paths keep `command_error(Reason::NotAvailable, ..message())` and WebSocket feeds keep their
  `error(.., "not_available", ..message())` frame.
- 33 literal sites in goat2-host-mcp `call_pipeline.rs`, goat2-host-ws `ws/mod.rs` and `ws/peer/panel.rs`, goat2-host-ports
  and goat2-host-core now name a variant. goat2-host-core production lines: net -32.
- Detector (`scripts/lib/ratchet-source.ts` `UNSHIPPED_HOME`): the `Self::Variant => "..."` arms in the home file are not
  counted; every `Unshipped::<Variant>` use in production Rust counts (not `REASON`, not `use` items); a file that
  imports variants counts every bare `Variant.surface()/.surface_error()/.message()` call. Any other literal in the
  home still counts. Measured count stays 38, ceiling stays 38: this is the follow-up the 2026-12-09 entry allowed
  ("single-source the refusal texts once the detector counts constant references").

## Gates

- A-Gate (xai/grok-4.7 xhigh): FAIL with one P1 (remote_symmetry's short freshSession text) already handled by
  `FreshSessionRemote`; P2 detector holes (variant import folding, `REASON`) fixed and pinned in
  `scripts/lib/ratchets.test.ts` (red first).

