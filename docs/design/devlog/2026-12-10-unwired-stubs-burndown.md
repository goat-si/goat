# 2026-12-10 unwired-stub-placeholders burndown

Lane: `goat2_unwired-stubs-burndown`, base `079b148782` (origin/goat2). Ratchet: `unwired-stub-placeholders`
(`scripts/lib/ratchet-source.ts`), ceiling 35, measured 35. Excluded paths (other open lanes): `apps/mobile/**`,
`apps/web/src/v1/**`, `crates/goat2-host-mcp*/**`, `crates/goat2-host-core/src/core/mcp*`, `crates/goat2-host-cua/**`,
desktop updates/preview/browser, `scripts/ratchets.json`.

## Outcome

All 35 findings were read in context (table below). One was a real wiring gap on the packaged host and is fixed here:
`subscribe_inbox` was refused with "this feed is not available yet" while restart recovery ran. Every other finding in
the lane's paths is an honest refusal of an option that has not shipped, wire compatibility, or a refusal only a
`WsHost` test double can reach. Rewording any of them would only hide them from the detector (the rule recorded in
[2026-12-09](./2026-12-09-unwired-stub-placeholders.md)), so the count stays 35 -> 35 and `scripts/ratchets.json` is untouched.

## The fix: inbox subscriptions during restart recovery

`crates/goat2-host/src/server.rs` starts serving `/ws` before recovery runs (P4-B serve-first), and recovery calls
`inbox_feed::start` (`crates/goat2-host-core/src/core/host_lifecycle.rs`) only after it has settled interrupted runs and
loaded the bots. Until then `Host::watch_inbox` is `None`, so a client that subscribed early got `not_available`
"this feed is not available yet". The v1 client runtime (`packages/v1/client-runtime/src/goat2/decisionMethod.ts`
`isRecoverableInboxError`) does not retry `not_available`, so its inbox stream stayed failed until the next reconnect.
A failed recovery never starts the feed, and the subscription got the same misleading text in place of the recovery error.

`crates/goat2-host-ws/src/ws/mod.rs` `SubscribeInbox` now runs in the subscription's own task. When the feed is not
there yet, the task waits for `WsHost::wait_operational` (the hook `QueryUsage` and `ClientSettingsGet` already use),
then serves the feed. After a failed recovery it refuses with the recovery error. Only a host that serves no inbox at
all (a test double) still gets `Unshipped::Feed`. Unsubscribing aborts a waiting task like any other subscription.

Red first: `60d1b29635` (goat2-host-ws: `subscribe_inbox_while_recovery_runs_waits_for_the_feed`,
`subscribe_inbox_after_a_failed_recovery_is_refused_with_the_recovery_error`, both failing on base with the
"not available yet" refusal) and `f7bf394d6a` (goat2-host core_behaviour:
`subscribe_inbox_while_recovering_gets_the_list_once_recovery_ran`, a real `Host` held in recovery behind the real
ws router). Fix: `d66b3b5d8e`.

## Triage (line numbers on base `079b148782`)

| # | Finding | Disposition |
|---|---|---|
| 1 | `apps/mobile/src/features/usage/UsageRouteSections.tsx:254` | Data limit (per-model daily totals do not exist); excluded path. Keep. |
| 2 | `apps/web/src/host/remoteAction.ts:13` | Remote Project settings is not forwarded by any host; its only caller is in `apps/web/src/v1/` (excluded). Unshipped feature. Keep. |
| 3 | `crates/goat2-host-checkpoint/src/checkpoint/lists.rs:211` | `diff_list` fallback for `tool-call`, unknown scopes and `commit` without a sha. No client asks the host for `tool-call` (the v1 Changes panel builds tool-call diffs itself). Retiring it is a contract decision on `DiffScope::ToolCall` (C4). Keep. |
| 4-7 | `goat2-host-core` `core/commands/execute_11_13.rs:97,126,232,258` | `freshSession` and webhook schedules on the WS schedule commands. Unshipped options whose MCP halves sit in excluded paths, so they have to ship together. Keep. |
| 8 | `goat2-host-core` `core/mcp_ops.rs:288` | Cross-thread attachments; excluded path. Keep. |
| 9-11 | `goat2-host-core` `core/mcp_ops/schedules.rs:816,830,839` | `freshSession` and webhook schedules; excluded path. Keep. |
| 12-13 | `goat2-host-core` `core/mcp_ops/thread_actions.rs:100,132` | Checkpoint fork and merge-back; excluded path. Keep. |
| 14 | `goat2-host-core` `mcp/remote_dispatch/peer_launch.rs:63` | `reportDelivery: "inbox"` (receiver check). Refused on every path, local included; GOAT 1 has no such mode (`packages/v1/contracts/src/remoteReports.ts:19`: `notify_only`, `next_turn`, `wake`). Owner decision: define and wire it, or drop it from `ReportDeliveryMode`. Keep. |
| 15-21 | `goat2-host-mcp` `mcp/call_pipeline.rs:984,987,1004,1011,1316,1343,1467` | Router prechecks for the options above; excluded path. Keep. |
| 22 | `goat2-host-ports` `api.rs:215` | `WsHost::watch_projects` default; the product `Host` returns forge's own reason. Test-double default. Keep. |
| 23 | `goat2-host-ports` `mcp/remote_dispatch.rs:87` | `reportDelivery: "inbox"` (sender check), as #14. Keep. |
| 24 | `goat2-host-ports` `remote_symmetry.rs:282` | `freshSession` on a remote schedule, as #4. Keep. |
| 25 | `goat2-host-ws` `ws/mod.rs:1760` (inbox) | **Wired here** (above). The arm stays for hosts that serve no inbox, so it still counts. |
| 26-32 | `goat2-host-ws` `ws/mod.rs:1767` attention, `1772` project clones, `1798` settings, `2131` fleet, `2141` fleet summary, `2162` host status, `2225` phones | The product `Host` (`core/commands.rs` `impl WsHost for Host`) always serves these; phones are created in `server.rs` before `/ws` serves. Only `WsHost` test doubles reach the refusals. Retiring them is a trait decision (required feeds with no `None` default, about 20 test hosts to update), not a wording change. Keep. |
| 33 | `goat2-host-ws` `ws/peer/panel.rs:339` | Peer settings subscription, as #26-32. Keep. |
| 34 | `goat2-host-ws` `ws/remote_panel/stream/unary.rs:87` | Matches the text hosts older than `d571171934` (2026-12-06, commit diffs) send, to tell the person to update that host. Wire compatibility. Keep. |
| 35 | `goat2-parity` `mesh30/server.rs:38` | The mesh-30 fake mirrors goat2-host's feed refusal on purpose; it follows the host's wording. Keep. |

## Follow-ups for the owner

- Decide `reportDelivery: "inbox"` (#14, #23): GOAT 1 has no such mode.
- Decide whether `WsHost` feeds that the product host always serves become required trait methods (#22, #26-33). That
  removes up to 10 findings honestly, at the cost of touching every `WsHost` test host.
- `DiffScope::ToolCall` is not requested by any client (#3): keep it as a reserved contract value, or remove it.

## Review

Round 1 (Codex gpt-6.1-terra xhigh, read-only): APPROVE, no P0/P1. Two P2s:

- The tests could open recovery before the subscription task had entered `wait_operational`. Fixed: the goat2-host-ws
  tests wait on the `Fake` `on_wait_operational` hook, a new test covers unsubscribing while the subscription waits,
  and the core_behaviour test waits for `StartupBarrier::waiting() == 1`. All three goat2-host-ws tests fail on the
  base router (the two waiting tests time out on the hook, the failed-recovery test gets the old text).
- A refused inbox subscription now leaves its finished task in the connection's subscription map until the client
  unsubscribes, replaces it or disconnects. Fix forward, no change: the map has no cap; the goat2 client unsubscribes
  the old id on every error and stops after its retry cap (`packages/goat2-client/src/feedCommands.ts`
  `scheduleInboxResync`); other subscription tasks that end (for example project clones once the host drops its
  sender) already leave their entries the same way. Sweeping finished entries globally would also drop frames that
  other finished subscriptions still have queued.

Noted: the wait has no deadline if recovery never ends. That matches every other P4-B waiter (commands, `QueryUsage`,
`ClientSettingsGet`, the cards answer).

## Verification

On cc-04 (Linux), on `913f4408fc` unless noted:

- `cargo test -p goat2-host-ws` (`RUST_TEST_THREADS=4`): 301 passed, 0 failed. With the base `ws/mod.rs` the three new
  tests fail (two time out waiting for the subscription to enter `wait_operational`, one gets "this feed is not
  available yet").
- `cargo fmt --all --check`: exit 0.
- `pnpm check:ratchets`: exit 0, `unwired-stub-placeholders 35 / 35`.
- `pnpm check:i18n`: 0 missing, 0 problems. `python3 scripts/v1-lift.py --check`: 0 problems.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

On mac-studio (macOS, review worktree), run by verification tasks:

- Red on `f7bf394d6a`: `cargo test -p goat2-host --test core_behaviour subscribe_inbox_while_recovering` exit 101 with an
  error frame `subId: in`, `not_available`, "this feed is not available yet".
- On `a8a75ca8af`: core_behaviour `startup_barrier` 3/3, `inbox_feed` 15 passed (1 measurement test ignored as on base),
  `inbox_frames` 7/7, `serve_first` 2/2, goat2-host-ws 289/289; `cargo fmt --all --check`,
  `cargo check --workspace --all-targets --locked` and `cargo clippy --workspace --tests --locked -- -D warnings`: exit 0.
- On `913f4408fc` (test-only change after review): `startup_barrier` 3/3, goat2-host-ws 290/290, the real-host test 20/20
  runs and the goat2-host-ws `subscribe_inbox_` filter 20/20 runs (5 tests each), `cargo fmt --all --check` and
  `cargo clippy --no-deps -p goat2-host-ws -p goat2-host --tests --locked -- -D warnings`: exit 0.

NOT RUN: full CI suite (`scripts/ci-full.sh`), Windows. The test counts differ between Linux and macOS because some
goat2-host-ws tests only run on one platform.
