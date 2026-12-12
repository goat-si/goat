# 2026-12-13 P13: the product's WebSocket feeds are required WsHost methods (unwired-stub-placeholders 35 -> 27)

Lane: P13-Ratchet-Burn, WP2. Base `868bcae59b7` (`origin/goat2`). Plan and A-Gate: section "WP2 (PR 2, Rust)" of
[2026-12-13-p13-ratchet-burn](./2026-12-13-p13-ratchet-burn.md); precedent:
[2026-12-10-unwired-stubs-burndown](./2026-12-10-unwired-stubs-burndown.md) (rewording a refusal only hides it; making the feeds
the product always serves required trait methods is the honest retirement).

## Change

- `crates/goat2-host-ports/src/api.rs`: `watch_attention`, `watch_project_clones`, `watch_settings` and `watch_host_status`
  are required and return their watch receiver (no `Option`, no default). `watch_projects` keeps its `Result` (forge can
  refuse in the product) and loses its default. The product `impl WsHost for Host`
  (`crates/goat2-host-core/src/core/commands/ws_host.rs`) already returned `Some` for all four; it is the only production
  implementor.
- `crates/goat2-host-ws`: the `Unshipped::Feed` arms for attention, project clones and settings (`dispatch.rs`), fleet,
  fleet summary and host status (`dispatch_rest.rs`) and peer settings (`peer/panel.rs`) go. Fleet usage keeps its own
  `serves_fleet_usage` refusal with the same text. Inbox (restart recovery) and phones (filled in a `OnceLock`) keep their
  `Option` and their `Unshipped::Feed` refusal: both are real product states.
- Production callers that matched on the `Option`: `ws/remote_app.rs` (computer use off still refuses with
  `computer_use_disabled`; a missing live-access fence still fails closed), `ws/feeds_status.rs` and
  `crates/goat2-host/src/server.rs` (the CUA engine attaches the settings it always got). The `remote_app_unavailable`
  branch for a missing settings feed was reachable only through a test double.
- Test hosts implement the methods: doubles return a receiver whose sender is dropped (each feed sends its current value
  once and ends; no loop spins), wrappers forward to the host they wrap. Two tests that only exercised the dead default were
  removed or trimmed: `attention_without_a_feed_is_refused_with_its_sub_id`, and the attention case of
  `inbox_without_a_feed_is_refused_with_its_sub_id` (which still checks the inbox refusal).
- `scripts/ratchets.json`: `unwired-stub-placeholders` 35 -> 27 (`Unshipped::` uses 32 -> 24 repo-wide). No refusal text
  was reworded; the detector is unchanged.

## Still counted (27)

As triaged in the plan: `freshSession` and webhook schedules (12), checkpoint fork and merge-back (4), cross-thread
attachments (2), `reportDelivery: "inbox"` (2, owner decision: define it or drop the enum value), the `DiffScope::ToolCall`
fallback and the old-host commit-diff text (2), inbox and phones (2), remote project settings and per-model daily usage
(2 TS literals), and the mesh-30 fake host's feed refusal (1, kept: it still refuses those subscriptions).

## Reviews

- C-Gate (Claude Opus 5.5 xhigh): PASS, no P0/P1; P3 fixed forward (Fake attention docs and blank lines kept, the inbox
  refusal test is straight-line). P3 left: the closed-channel block repeated across about fifteen doubles could become one
  test helper.
- C-Gate (xAI Grok 4.7 xhigh): PASS, no P0/P1; same P3.

## Verification

On the Mac mini review worktree (this MacBook was overloaded), commit `bc9bddc62ba`, `RUST_TEST_THREADS=4`:

- `scripts/disk-preflight.sh`: ok. `cargo fmt --all --check`: exit 0. `cargo check --workspace --all-targets --locked`: exit 0.
- `cargo clippy --no-deps -p goat2-host-ports -p goat2-host-ws -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings`: exit 0.
- `cargo test -p goat2-host-ports`: 240 passed. `cargo test -p goat2-host-core`: 813 passed, 2 ignored.
  `cargo test -p goat2-host --lib`: 110 passed. `cargo test -p goat2-host` on the 13 integration targets whose hosts
  changed (admission, inbox_feed, mcp_control_extended, pen_links_two_hosts, remote_app_pen2, remote_fleet_routing,
  remote_panels, remote_provider_flows, remote_settings, remote_settings_mcp, remote_skills_mcp, remote_storage,
  remote_thread_view): 235 passed, 1 ignored.
- `cargo test -p goat2-host-ws`: 419 passed, 1 ignored, 1 failed: `wire_budget` scenario #20 exceeds its virtual-time
  limit (5600 ms). It fails the same way on base `868bcae59b7` (two runs there), so it is not from this change.

On this MacBook: `pnpm check:ratchets` exit 0 (`unwired-stub-placeholders 27/27`), `cargo fmt --all --check` exit 0 on
the follow-up test-only commit, `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: the follow-up commit's two touched test files were not re-run on the Mac mini (`ws/tests.rs` and
`ws/host_tests.rs` changed only doc comments, blank lines and one loop into straight-line code); Windows and Linux.
