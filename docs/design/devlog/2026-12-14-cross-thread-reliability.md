# Cross-thread delivery and replay

Base `3d207004354c61500655ca3f7f38ad836afaf75c`. Keep the five #5975 paths unchanged.

## Plan and audit

- Preserve the closed MCP mode decoder in `crates/goat2-host-api/src/api/mcp_args.rs:139` and actor refusal in `crates/goat2-host-core/src/core/actor/accept.rs:389`. Queue is an invalid mode. Check a Pen 2 retry before the receiver consults its journal at `crates/goat2-host-core/src/mcp/remote_dispatch/peer_send.rs:392`.
- Compare local and remote message IDs, ordered acceptance, offline retry by name and node ID, and a run-end wait over the loopback peer router. Preserve the v1 remote wait margin (origin/dev, apps/server/src/mcp/HostThreadsMcpService.ts:766). Avoid replaying an unkeyed write after an ambiguous disconnect.
- Check that a suppressed report at `crates/goat2-host-core/src/mcp/remote_dispatch/deliver_report.rs:158` stays suppressed on first answer and keyed replay. Exercise launch correlation and recovery with persisted state.
- Run focused regressions before and after, touched-crate tests and Clippy, format, ratchets, layers, discipline and independent Astra/Grok reviews. Ready PR only during freeze.

## Failing checks on the base

- `cargo test -p goat2-host --test remote_dispatch_pen2 message_reliability` first ran three tests. All three failed. The receiver returned a deduplicated success for an unknown mode, the remote message ID was null, and a suppressed report claimed delivery.
- `cargo test -p goat2-host-mcp remote_run_wait_guard` failed the plain remote wait budget check. The edge allowed 60 seconds versus up to 30 seconds for handshake, 60 for waiting and 60 for the answer.
