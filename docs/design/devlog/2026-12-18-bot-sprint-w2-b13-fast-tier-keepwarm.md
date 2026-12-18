# Bot sprint W2-B13: fast-tier turn routing, 1-hour cache keepwarm and expiry compaction, OpenAI `strict`

Backlog: B-13. Branch `feat/bot-sprint-w2-b13-fast-tier-keepwarm` from `origin/goat2` `7bb52514`.

## Goal

- A bot can opt in to fast replies: a person's quick message runs on a faster sibling model of the
  bot's **own provider instance** (or a lower reasoning effort), recorded on the run, never across
  instances. Off by default.
- A bot can opt in to a 1-hour prompt-cache policy: keep the cache warm with one small cached request
  about every 50 minutes for a chosen window (Off / 3h / 6h / 12h / 24h), or compact a large quiet
  conversation once at 90% of the cache lifetime. Off by default, Claude subscription (1-hour cache)
  only.
- OpenAI tool schemas get `"strict": false` only on a route proven to validate arguments and mediate
  permissions host-side; everywhere else the key is omitted.

## Loop

`$cxc-loop` is not installed on the lane VM; the lane followed Plan, Audit, Build, Check, Done by
hand (this entry). Sub-lanes: Grok 4.7 (keepwarm manager; its run ended on a provider billing limit
right after its 27 tests passed, the lane owner finished verification), Kimi 3.1 (web settings and
inspector, OpenAI `strict` resolver; its first run ended on a provider rate limit and a second run
finished it). Independent review: Astra 6.3 (high effort, default tier).

## Baseline & audit evidence (inferred from reading code at `7bb52514`)

- `crates/goat2-host-ports/src/bot/fast_tier.rs`: `classify_fast_tier` and `FAST_TIER_HINT` already
  ship; the model never changes (S5c-C1a). This lane leaves the file byte-identical, and
  `crates/goat2-host/tests/bot_runtime.rs` too.
- `crates/goat2-host-core/src/core/actor/started.rs` `turn_model_inner`: the per-reply model plan
  (one-reply override, approved backup) with a `FallbackReason`; it returns early while the bot
  model policy switch (`GOAT2_BOT_OFFLINE_MODEL_POLICY`) is off, which is the default.
- Layer DAG (`scripts/check-layers.py`): contracts L0, engine-api L0, host-ports L4, host-core L5,
  host-bot L6, host L8. Ratchets `host-core-src-lines` (91,495) and `goat2-host-src-lines` (14,339) sit
  exactly at their maximum on the base: host-core and the facade may not grow.
- No engine exposes a cache-only request today. Native compaction exists only as a `/compact` input
  on Codex, Pi, Omo and MHC drivers (`classify_input` in `crates/goat2-engine-api/src/lib/session_spec.rs`).
- `StreamingToolCallAssembler` (`crates/goat2-engine-api/src/tool_assembler.rs`) is referenced only
  by its own tests, and no host crate serializes OpenAI tool schemas itself.
- The brief names `apps/web/src/settings/bots/`; the real folder is `apps/web/src/settings/bot/`.

## Decisions

- **Contracts (L0)**: `crates/goat2-contracts/src/bot_turn_economy.rs` (included from `bot.rs`):
  `BotFastRoutingConfig`, `BotCachePolicyConfig`, `validate_turn_economy`, read-only
  `CacheKeepWarmStatus` with open enums for state, action and stop reason. `BotProfile.fastRouting` /
  `cachePolicy` (absent = off), `update_bot.fastRouting` / `cachePolicy`, wire-only
  `ThreadCard.cacheKeepWarm`, `FallbackKind::fast_route`, `host_status.botTurnEconomy`. A paired phone's
  model-only `update_bot` (`crates/goat2-host-ws/src/ws/phone_roster.rs`, exhaustive on purpose) must
  carry neither new field.
- **Part A**: pure resolver `crates/goat2-host-ports/src/bot/fast_route.rs` (new module, classifier
  untouched). Host adapter `crates/goat2-host-bot/src/bot/fast_route.rs` behind default-`None`
  `BotRuntime::fast_route`. Host-core asks only when the plan is the thread's own model, with or
  without the model policy switch, and records the route on `run.accepted.actualExecution` (kind
  `fast_route`) even with the switch off. The Pool quorum fence applies as for a backup model.
- Pinned model = the thread's model differs from the bot's default, or a one-reply override. Pinned
  effort = the thread's effort differs from the bot's default effort; the bot-level
  `allowEffortDowngrade` switch is the person's consent to lower the default effort. A primary that is
  itself a fast model looks for no sibling. Unknown context usage never fits a candidate.
- Refused fast models (Stage 1, Fleet Hub decision Option (a), 2026-12-18): the zero-side-effect
  fallback is the pre-send check. A candidate the model check (`model_policy::classify` on the same
  instance's catalog) refuses now is never picked, so the turn runs on the primary without sending
  anything. After a send, a declined fast start keeps the usual fail-closed resend hold: nothing is
  resent automatically and nothing is latched. The earlier latch, the `engine_api::model_refused`
  reason prefix and the automatic retry were removed (C-Gate rounds 1-3).
- "From a person" uses `queue_policy::is_person_message` (a usage-limit retry keeps the person's
  source but is not their message). "Pinned" compares the chat's whole selection (model, effort,
  variant) with the bot's default.
- **Part B**: seam `crates/goat2-host-ports/src/bot/cache_lifecycle.rs` (`BotCacheLifecycleHook`,
  `CacheLifecyclePort`, constants); manager `crates/goat2-host-bot/src/bot/cache_keepwarm.rs`; host
  wiring `crates/goat2-host-bot/src/bot/cache_lifecycle.rs`. The bot services (installed by the facade
  through `HostOptions.bot_runtime`) own the hook and drive it from their existing start, shutdown,
  input-accepted and run-finished hooks; host-core only serves the card status and forwards a policy
  change through two default-off `BotRuntime` methods. Host-core never depends on host-bot.
- The first cut held the hook in host-core (`HostOptions.cache_lifecycle`, a `Msg::CacheRequest` actor
  message, the request on `EngineSession`). That grew host-core by 505 production lines and the facade
  by 4, past both ratchets. The final cut moves the request to
  `EngineFactory::cache_keepwarm_ping(engine_ref)` (a cache-only request reuses the provider's cached
  prefix, not the live process), so host-bot needs no actor message.
- Ratchets: host-core's own B-13 seams are 87 production lines; the test-only fault hooks
  `core/pr_watch/write_faults.rs` (already `cfg(test | test-support)`, no host dependencies) moved down
  verbatim to `crates/goat2-host-ports/src/core/pr_watch_write_faults.rs` and are re-exported at the
  old path (host-core's `test-support` feature now enables host-ports' `test-support`). Net host-core
  change: 0 lines. Facade: 0.
- 1-hour class: only `claudeAgent` with a subscription sign-in. `derive_auth_source` also reports a
  signed-in Codex (ChatGPT) instance as a subscription, but that cache is not known to live an hour,
  so it is never pinged or compacted on the 54-minute schedule.
- Both cache operations are engine-factory operations (`cache_keepwarm_ping`, `cache_expiry_compact`,
  `supports_cache_keepwarm`; defaults unsupported), never a message in the thread. The port checks
  again at dispatch: thread idle, the bot's policy still enables that action, the instance still has
  the 1-hour class, and an engine factory that serves the operation (asked through the side-effect-free
  `Providers::factory_of_instance`, also used for the capability probe). Nothing is armed for a thread
  whose engine cannot serve the requests, and a busy retry never runs past the window. Any
  `update_bot.cachePolicy` forgets what was armed; the next completed turn arms
  the new policy. Generations come from one process-wide counter; a dispatched compaction is charged
  its estimate. `host_status.botCacheKeepwarm` is true only when an engine supports the operations,
  and the web cache section shows only then (Fast Replies show with `botTurnEconomy`).
- **Part C**: `crates/goat2-engine-api/src/tool_schema_strict.rs`: fail-closed
  `resolve_openai_tool_strict` (None unless `supports_strict_mode == Some(true)` and host argument
  validation and permission mediation are both wired; an override never forces emission), JSON
  application for Chat and Responses shapes with stale-key removal, and `LIVE_ROUTE` (resolves None).

## Known gaps

- **Open gap (Stage 2 follow-up)**: an automatic post-send retry on the bot's own model after a
  provider rejects a fast model needs a driver-owned typed result (e.g. `TurnStartResult::ModelRefused`)
  returned by the real refusal paths (Codex, ACP `ModelWrite::Unavailable`) and engine-side
  side-effect tracking for early-published runs (MCP actions, `ChildStarted`, `UserNotified`), so a
  retry is proven side-effect free. Until then a declined fast start waits behind the resend request.
- Part B ships behind a switch: no engine driver implements the cache operations yet, so
  `host_status.botCacheKeepwarm` is false on every host today and the cache settings stay hidden.
  The scheduler, dual-clock guard, budget, status, dispatch checks and card overlay are wired and
  tested (fake port; live fake host for the port, gating and overlay). A Claude driver implementing
  `cache_keepwarm_ping` / `cache_expiry_compact` turns it on with no further host change; before that,
  dispatch should also revalidate the exact allowed target and the armed session (C-Gate P2).
- The web card is hidden for another machine's bot (Settings scoped to a remote machine): this host's
  capabilities say nothing about that machine's host, and no remote host status is read yet.
- No provider serializer emits OpenAI tool schemas yet; Part C resolves None on every live route.

## C-Gate (Astra 6.3, high effort, default tier)

- Round 1 (`8d2ba4f3`): FAIL, 8 P1. Fixed in `14bd768c` (see Decisions).
- Round 2 (`14bd768c`): FAIL, 1 P1: with no automatic retry a provider model refusal gets none.
  Fixed in `df17c81d` with a typed reason prefix and a fenced decision.
- Round 3 (`df17c81d`): FAIL, 2 P1, both on the same post-send retry path:
  1. A reason prefix on free-form `Declined` text is not typed proof (Codex forwards RPC error text
     verbatim), and no production driver builds `model_refused`. Required: a driver-owned typed
     result (e.g. a new `TurnStartResult` kind) wired in real refusal paths (ACP
     `ModelWrite::Unavailable`, Codex), with a test that matching RPC text stays an ordinary decline.
  2. "Nothing reached the engine" is inferred from the fold's `active_run_reached_engine`, which
     `ChildStarted` / `UserNotified` never set and which an early-published run can bypass with MCP
     actions. Required: a matching active run plus a proven untouched start gate or explicit
     side-effect tracking.
  P2s open: stop-held `queued_run.start` retry selection; the retry marker can be cleared by another
  input leading a speculative plan; dispatch should revalidate the exact allowed target and armed
  session before a live driver ships; the web card reads home capabilities for a remote bot.
- The same path failed three rounds running, so the lane stopped (LOOP-PESSIMIST-01) and asked
  the Fleet Hub, which approved Option (a) for Stage 1 (above) and the Stage 2 open gap. Applied on
  top of `df17c81d`: post-send retry, latch and reason prefix removed; `begin_run.rs` is byte-identical
  to base; the web card hides for remote bots. The P2s on the retry marker and the stop-held
  `queued_run.start` retry no longer apply.
- Round 4 (final, against the Option (a) contract): see below.

## Verification (fresh, this VM)

(final run below)
