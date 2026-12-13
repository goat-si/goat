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

## Decisions and proof

- Test commits `32ccb7cbe4` and `f7d48669b3` cover admission, replay and the edge deadline. An empty success used to return only the host. `492f772326` validates the input receipt on the caller and rejects unknown modes on the receiver before deduplication. It also refuses invalid approvals before writing the approval store. The sender still accepts legacy input IDs.
- The same change checks report acknowledgements against the origin and delivery policy, uses the existing log lookup that propagates read failures, and replays the immutable launch delivery mode. It adds no journal fields. The wait change only extends the outer MCP guard for a remote run wait.
- A review found a lost acknowledgement after a successful unkeyed report could cause a second wake. `2a321c8af3` reproduced Unavailable instead of UnknownOutcome (7 passed, 1 failed). `16d3a3dc29` makes an ambiguous unkeyed write non-retryable. A keyed retry reuses its sequence. Collapsing unkeyed reports by summary would lose intentional identical reports.
- The two A reviews identified the protected local typed entry point and the need to separate pre-send retries from ambiguous writes. The JSON decoder rejects an invalid mode. A Rust caller directly constructing an invalid request can still hit the local replay or idle-child registration branch at `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_send.rs:377,499` before actor validation. Referred to the #5975 owner via the coordinator.
- Source audit on the base found node ID, bound device ID and unique name resolution at `crates/goat2-host-mesh/src/pen_links/peers.rs:211`. Remote read and status use the peer scope guard at `crates/goat2-host-core/src/mcp/remote_dispatch/peer_thread_ops.rs:68`. Fleet list fan-out is bounded at `crates/goat2-host-core/src/mcp/remote_dispatch/remote_list.rs:210`. Attachment paths are admitted on their owning OS at `crates/goat2-host-assets/src/assets/agent_files.rs:424,493`. No cross-platform path rewriting was added.
- On `16d3a3dc29`, `cargo test --locked -p goat2-host-core -p goat2-host-mcp -p goat2-host-peer -p goat2-host --test remote_dispatch_pen2 message_reliability` passed all 8 tests. Clippy with those packages and `--all-targets -- -D warnings`, `cargo fmt --check`, `pnpm check:ratchets`, `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` and `node scripts/check-discipline.ts origin/goat2 HEAD` passed. The production line counter measured a net change of -3 lines in host-core.
- Both Astra and Grok found the unkeyed lost acknowledgement in their first code reviews and approved its fix on `16d3a3dc29`. The final change after that review is this log.
- On that code, the same four packages with `cargo test --locked --no-fail-fast --lib --bins --test remote_dispatch_pen2 --test core_behaviour` passed 1,536 tests including 133 Pen 2 and 335 core behaviour tests. One existing herdr-core smoke was ignored. The separate `--doc` command exited 0 with zero tests. No dSYM bundles were found.
- NOT RUN: The remaining host integration binaries. The unsliced run was interrupted during linking when the lane target exceeded the 15 GB budget. The focused run superseded the earlier partial run. No physical cross-OS mesh or Windows runtime run. Fast CI is tracked on the PR, with no opt-in jobs under the release freeze.
