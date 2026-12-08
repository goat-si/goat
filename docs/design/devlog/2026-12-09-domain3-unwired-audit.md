# Domain 3 unwired audit: bot, scheduler/webhooks/goals, memory

## Goal
Map code in Domain 3 (GOAT bot, scheduled tasks and webhooks, thread goals, `goat2-memory` and
`goat2-host-memory`) that is declared and implemented but whose caller or consumer is missing, and
land the highest-impact conflict-free fix as Cycle 1.

## Baseline & Audit Evidence
Baseline `6733ec3d23` (goat2, 2026-12-09). Method (observed): a caller count over `crates/` of every
non-test `pub`/`pub(crate)` fn in scope, a field-read count for contract structs, an `rg` for
`#[allow(dead_code)]`/"next slice"/"not wired" markers, then manual tracing of every candidate to
its dispatch (MCP `handlers.rs` -> `mcp_ops.rs`, WS commands, actor hooks) or UI consumer
(`apps/web`). Three gpt-6-luna medium research children ran in parallel; none confirmed a candidate
on its own, so every row below was traced by hand at `6733ec3d23`.

| # | path:line | Declared | Broken layer | Sev |
|---|---|---|---|---|
| 1 | crates/goat2-host-core/src/bot/watchdog.rs:1655 | `BotWorkRow.resumeAt` / `waiting_reset` row | Producer missing: the row turned `waiting_reset` only from an open `usage_limit` request, which nothing opens; the live usage-limit wait (`ThreadCard.providerWait`, class `usage_limit`) never reached the Work list (`BotOverviewTasks.tsx:218`). **Fixed in Cycle 1.** | P1 |
| 2 | crates/goat2-contracts/src/card.rs:238 | `RequestKind::UsageLimit` request ("opened from `EngineEvent::UsageLimited`, withdrawn when the limit clears") | Producer missing: no `EngineEvent::UsageLimited` exists and no production code appends a `usage_limit` `RequestOpened`. Consumers wait on it: bot/alerts.rs:713, bot/decisions.rs:316, host-ws feeds_inbox.rs:284, thread-store fold.rs:911, web notifications/cards.ts:59. Fix lives in the actor run lifecycle (outside this lane). | P1 |
| 3 | crates/goat2-contracts/src/bot.rs:398 | `BotWorkRow.deliverables` | Producer missing (documented "not produced yet"); UI renders it (BotOverviewTasks.tsx:235). | P2 |
| 4 | crates/goat2-host-core/src/bot/mod.rs:135 | `has_active_wait` ("watcher integration in the next slice") | Caller missing; `active_wait_count` is the used path. | P2 |
| 5 | crates/goat2-host-core/src/bot/waits.rs:716-1714, waits_ssrf.rs:3 | `#[allow(dead_code)]` on wait_until/list_waits/cancel_wait, validators, SSRF module | Stale allows: all are wired (`core/mcp_ops.rs:1362`, `waits.rs:1467`, `waits.rs:3380`). Cleanup only. | P2 |
| 6 | crates/goat2-memory/src/forget.rs:460 | `record_device_purge_ack` / `ForgetTombstone.purged_devices` | Caller missing; superseded by the tombstone ACK ledger (`host-memory service/sync.rs:8-31`, served on `memory.status`). | P2 |
| 7 | crates/goat2-host-memory/src/memory/mcp.rs:510, :550 | unscoped `handle_source` / `handle_status` | Caller missing; MCP uses `*_with_scope` (`mcp_ops.rs:1044`, `:1057`). | P2 |
| 8 | crates/goat2-host-memory/src/memory/service/dreams.rs:157 | `start_dream_scheduler` (legacy) | Caller missing; host starts `start_transactional_dream_scheduler` (`host_services.rs:538`). | P2 |
| 9 | crates/goat2-host-gateway/src/gateway/store.rs:550 | `record_replay_nonces` | Caller missing; nonces persist in the outbox transaction (`outbox.rs:146`). | P2 |
| 10 | crates/goat2-host-gateway/src/gateway/webhooks.rs:266 | `InboundWebhookRequest::with_delivery_id` | Caller missing: ingress (`host-core gateway/mod.rs:135`) never sets `delivery_id`; GitHub falls back to `X-GitHub-Delivery`, other schemes dedupe by timestamp. | P2 |
| 11 | crates/goat2-host-memory/src/memory/watcher.rs:859-873 | `notify_internal_remove/_sync_from_disk/_batch` | Caller missing; superseded by `begin_internal_mutation` guards. | P2 |
| 12 | crates/goat2-host-memory/src/memory/model_manager.rs:731, :894 | `is_metered_network`, `download_forced` | Caller missing; live path is `is_metered_network_live` and `spawn_background_download(force)` (`service/semantic.rs:46`). | P2 |
| 13 | crates/goat2-memory/src/history.rs:242, :360, :479; sync_db.rs:360; semantic.rs:1055; budget.rs:68; paths.rs:711 | `append_history`, `scrub_file_history`, `trim_all_history`, `delete_lww`, `upsert_path`, `total_sync_dir_bytes`, `is_bot_episodic_path` | No caller in crates/ (store methods cover each path). | P2 |
| 14 | crates/goat2-host-ports/src/scheduled_tasks/store.rs:790 | `record_run_finished` | Test-only wrapper; runner uses `record_run_settled` (`runner.rs:2067`). | P2 |
| 15 | crates/goat2-host-gateway/src/gateway/share_links.rs:85; mcp_servers/mod.rs:385 | `generate_random`, `with_secret_store` | No caller. | P2 |

Checked and wired (no row): scheduled quiet answers (`quiet.rs:156` <- `bot/mod.rs:670`), memory
MCP ops, tombstone purge progress, transactional dream scheduler, webhook replay persistence.
No P0 found.

## Cycle 1
Fix row 1 in `crates/goat2-host-core/src/bot/watchdog.rs` (`work_rows`): a running worker with no
open request or ask whose in-memory `providerWait` is a `usage_limit` retry (or exhausted) is
`waiting_reset`, since the wait began, with `resumeAt` from the failure's `resetAt` when the provider
named one. Live refresh: the actor serves a provider wait by republishing the card as
`CardUpdate::Refreshed` (core/actor/waits.rs, same cardSeq), which the bot supervisor ignored, so the
bot supervisor now sends the bot's changed rows on a worker's `Refreshed` card too (before, only the
30 s tick would have).

Red-First (observed): `bot::work_ledger_tests::a_worker_waiting_on_a_usage_limit_retry_is_waiting_reset`
failed at the baseline (row `Working`, expected `WaitingReset`);
`a_refreshed_worker_card_sends_the_changed_rows` failed without the supervisor's `Refreshed` arm
(no `bot_work_changed` within 10 s). Both pass with the fix.

Review (gpt-6.1-terra xhigh, round 1): PASS, no P0/P1. P2s: the refresh lag (fixed above); a
run already marked `no_progress` stays `no_progress` when it enters a usage-limit retry (the stall
scan does not pause during a provider wait, pre-existing precedence); `resumeAt` is the provider's
reset time, while the host still gives up on the retry after its budget (core/provider_wait.rs).

Checks (observed, Linux): `cargo fmt --all --check`; `cargo clippy -p goat2-host-core --all-targets
-- -D warnings`; `cargo test -p goat2-host-core` (1459 passed, 3 ignored); `cargo test -p goat2-host
--test bot_runtime` (102 passed); `pnpm check:ratchets` pass.

NOT RUN: `cargo test --workspace`, macOS/Windows runs, packaged-app manual check of the Work list.

## Open
Row 2 (open/withdraw a `usage_limit` request from the run lifecycle) belongs to the actor owner;
rows 3-15 are cleanup candidates.

