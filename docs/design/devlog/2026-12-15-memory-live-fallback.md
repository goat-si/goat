# Memory on a single signed-in Hub

## Audit and design at 4f6ac622f7ff

C4 review scope covers provider egress and persisted progress. Paths below are under
`crates/goat2-host-memory/src/memory/` unless qualified. These findings come from source inspection.

* A headless Hub can have no catalog. `crates/goat2-host-core/src/core/host_lifecycle.rs:168-170`
  defers probes, `host_services.rs:496-498` only reads the cache and
  `crates/goat2-host-core/src/memory/agentic_dream.rs:259-267` explicitly refreshes and grants in a test.
  Demand a bounded initial probe on eligible memory work through a weak host reference. Reuse the
  providers service, refresh stale results on demand, and read current rows before dispatch.
  Never probe from status rendering or on every boot.
* `dream/model_tier.rs:399-411,668-674` accepts unknown authentication and an empty catalog for
  pins. `extract/llm.rs:241-259,299-311,324-330` also accepts Warning, invents a default on
  absence and rejects an only, unpriced ordinary chat model. Share live eligibility and the
  existing lightweight ranker. Require enabled, installed, ready, authenticated, startable and a
  reported usable chat model. Preserve strict MCP capability and the existing context floor for
  Auto dreaming. Prefer a valid Memory pin, then live Auto. Respect deterministic mode, revocations,
  allowlists, isolation, privacy and project/pressure boundaries. An unreadable policy must not
  grant egress (`extract/llm.rs:358-360`, `dream.rs:425-427`).
* `dream/transaction.rs:350-355,409-419,493-518,752-759` makes one attempt. Even an empty
  success becomes an agentic plan. `extract/llm.rs:403-415,519-543` can discard a durable
  signal after empty arrays. Limit actual execution to two distinct pairs per stage. Prefer
  another ready provider for failover, otherwise a sibling. Recheck consent, isolate each
  attempt in a fresh sandbox and drop pin options on Auto. Stop on cancellation or policy
  denial. Route exhausted attempts to existing local extraction and consolidation. Preserve
  verified read-and-summarize no-ops and rejected edit receipts. Use bounded cause codes without
  raw CLI text, including after successful retry.
* `service/store_ops.rs:206-243,265-271` hides fallback on agentic success and
  `dream/transaction.rs:234-237` replaces the last run on idle ticks. Keep the live next model
  and mode distinct from actual last tier/model per `crates/goat2-contracts/src/memory.rs:764-787`.
  Keep the last outcome and actual reason through skipped ticks.
* `service/background.rs:89-103` counts before async append. The scheduler first checks after
  an hour (`dream/scheduler.rs:206-220`, `crates/goat2-host-mesh/src/memory/sync.rs:74-78`).
  Wake a gated check after durable append, allow the first useful batch on a fresh Hub, keep
  subsequent cadence, single flight, disabled state and leader checks. No election rewrite needed.
  Local Hub and zero-peer cases already elect locally (`crates/goat2-host-mesh/src/memory/dream.rs:80-94,119-125,146-154,179-192`).
* `dream/transaction/commit.rs:597-652` stamps an empty run and can consume a silent agent response.
  Preserve pending work and last successful time without progress. Retain separate fair traversal
  and bounded stall backoff (`dream/stores.rs:275-309`), skipped targets, pending L1 and retention
  guards. Guard against cleanup bypassing stall backoff (`dream/transaction.rs:213-235`).
  The legacy cycle already bounds poison inputs (`dream/cycle.rs:207`). Recall is local
  (`recall/terms.rs:334-382`), indexed by `service/background.rs:45-48`. No prompt or UI change.
  GOAT 1 at bd37d35b333b has Hub settings and receipts
  (`apps/server/src/memory/MemoryHubSettings.ts:6-30`), no equivalent transactional runner to lift.

## Proof and rollback

Before production changes, review this plan and reproduce with isolated provider factories for
Codex, Antigravity and Claude, stale/empty catalogs, denied routes, runtime failures, empty
output, scheduler and cursor cases. Verify the real bridge, committed or staged writes, last
status, skipped ticks and retry limits. Run the three requested library suites, host memory
integrations, touched-crate Clippy, formatting, layers, ratchets, discipline and diff checks.
Review the exact head independently before a single push. No schema, dependency or cap changes.
Revert the code commits to restore old selection and cadence without a data conversion.

NOT RUN: implementation and verification pending D-1.

## D-1 corrections after review of 066ac6f472

The first review found four P1s. These requirements supersede the corresponding plan details.

1. Codex-only uses **local Stage 1 extraction and strict MCP Codex dreaming**. Never send memory
   to ordinary Codex generate_text (crates/goat2-engine-codex/src/text_generation.rs:219-244).
   Limit the production Stage 1 bridge to verified tool-disabled drivers, including Claude and
   Antigravity. Exercise the bridge with a Codex factory that would record any accidental call.
2. Require affirmative freshness. On the host accept only recent checkedAt and catalog timestamps
   (bounded age, reject malformed/future data) and reject cached or curated fallback rows.
   Read this filtered snapshot again before each attempt, even if refresh returned success
   (crates/goat2-host-engines/src/providers/refresh.rs:630-635,668-674). Test a stale signed-in
   result surviving refresh, missing models and unknown authentication. Fake live probes stamp
   current time. Keep the GOAT 1 fail-closed principle (bd37d35b333b,
   apps/server/src/memory/MemoryProviderPolicy.ts:9-18,41-61) using existing GOAT 2 policy reads.
3. At the locked pending-envelope merge (dream/transaction/commit.rs:461-482,548-564)
   defer a new agentic proposal when that path already awaits approval. Preserve the original
   proposal and mark its target skipped so the new source stays retryable. Cover both USER.md
   and MEMORY.md across consecutive automatic runs. Keep deterministic MEMORY.md accumulation.
4. Gate post-run writes in service/dreams.rs:106-114 on actual completion. A follower, disabled
   service, cadence skip or busy slot must never archive tasks or refresh sources after rejection.
   Prove with a due resolved-task fixture. Automatic wakes must never use the manual force path.

## Implementation and observed proof

D-1 passed with 0 P0 and 0 P1 on 49a1de430e04 after the four corrections. Test-only
commits 1eeea13b28 and 89bfb278a3 reproduce the failures. On the unmodified production
base, `cargo test --locked -p goat2-host-core --lib cold_hub` failed 4/4 and
`cargo test --locked -p goat2-host-memory --lib live_fallback` failed 13/13.
The additional tests exposed three more failures before lifecycle edits. Cleanup ignored
backoff, the normal gate kept retrying three stalled sweeps and append never woke the scheduler.
At 4f6ac622f7ff `dream/agentic_telemetry.rs:329-351` capped the prompt but
`dream/transaction/commit.rs:629-640` consumed even omitted items. The separate
`live_fallback_never_consumes` test reproduced 180 consumed in one run.

6a80043308 uses the provider service and a weak host reference. Demand probes have a 10 s
answer budget and 60 s cooldown. Live authenticated rows expire after 15 min. Claude
extraction requests launch-time isolation. Codex consolidates through strict MCP only.
Each stage attempts at most two pairs. New proposals never replace a pending agentic
target. Successful agent runs consume only the visible prefix. New shared appends rearm
stalled sweeps and wake a gated check. Only a standalone first batch lowers the session
threshold. The status test now seeds actual durable work before asserting a drain.

During implementation the four cold Hub regressions and 19 focused memory tests passed.
The full host-memory suite passed 335/335 before adding the last two focused tests.
Final exact-head results belong in the PR verification section.
NOT RUN: personal provider accounts and paid CLI turns. The host tests use isolated fake
factories with real strict MCP transport. No Web, mobile, prompt or contract files changed.

## Exact-head review corrections at 9bd618ea90

The first final review found four P1s. Keep scope at the Memory boundary and correct the
two upstream sources of false live inventory so the bridge can distinguish evidence from
defaults. No new protocol fields or changes to normal session model choices.

* Stage 1 must consult live service enablement and hydrated policy before dispatch and
  again after awaited work (`service/policy.rs:32-39,96-126`, `extract/llm.rs:354-427`).
* Antigravity publishes before its catalog completes
  (`crates/goat2-engine-acp/src/probe_antigravity.rs:910-955,978-994`). Preserve the original
  observation time, mark an in-flight or failed snapshot cached and use the provider watch
  channel for a bounded wait for completion when no eligible row exists.
* Claude merges a static manifest with initialize reports
  (`crates/goat2-engine-claude/src/probe.rs:429-431,830-845`). Preserve the picker and flag
  which models actually support generation from the current response. An empty or failed
  inventory remains curated. Test the provider adapters directly and run both engine suites.
* The combined library gate showed `recall/tests/v3.rs:61` ranking filler ahead of a named
  entity. The isolated rerun passed. Exercise mixed probe scores deterministically and keep
  named entities and due work ahead of filler after scope and relevance filtering.

## Review regression results

At fe01bc5944 the two provider probe tests failed against the old adapters. Antigravity
returned no provenance while a check was running. Claude had no positive generation signal for
the reported gateway model. The two Stage 1 egress tests and mixed-score recall test all failed.
Both probe tests and all three host-memory regressions subsequently passed. A separate regression
showed an append racing the third stalled sweep could lose its wake when the cursor was saved.

60f04b8266 checks service policy generation, live enablement and settings as well as persisted
revocations. Claude keeps the manifest visible and marks positive generation support for
reported IDs. Antigravity keeps observation time across status probes. In addition to the
10 s initial refresh, an outstanding Antigravity inventory gets up to 20 s on the provider
watch channel when no eligible row is available. No retry polling. The cursor merge rearms a
concurrent append. The named-entity boost covers one missing full-text search contribution
after relevance checks. No changes to project labels, routing, the Web app or schema.
NOT RUN: real account sign-ins. Final verification uses test providers and local fixtures.

## Withdrawal during a transaction

Review of b90d828199 confirmed the previous four corrections and identified stale Auto
options at `dream/transaction.rs:305-308,384-392` and disabled service fallback into
commit at `dream/transaction/commit.rs:58-110`. All three withdrawal tests in 1c3023a931
failed before the fix. The transaction now rechecks live and persisted denials, cancels
on withdrawal, and takes the existing policy read permit across durable commit after the
leader recheck. A shared early-return helper replaces duplicate skipped-result assembly.
`cargo test --locked -p goat2-host-memory --lib live_fallback` passed 27/27 with these
guards. The legacy semantic path also reads current policy before dispatch. A final
independent pass and exact-head gates are required by the originating task before publication.

## Revalidation after strict startup

Review of 4118072015 confirmed the earlier transaction guards. It found that provider
startup could outlast authorization (`dream/agentic_mcp.rs:568-615`) and a failed settings
save could leave stale authorization on disk (`service.rs:755-765`). At 704f031b35,
`cargo test --locked -p goat2-host-memory -p goat2-host-core --lib --no-fail-fast live_denial`
failed all three tests. Both stages now intersect active rules with the durable policy.
A missing file is distinct from an existing blank policy, which denies model use while
allowing local consolidation. The strict session checks the current target, permissions
and settings after startup, before sending the first prompt, and shuts down on refusal.
The two host-memory denial regressions passed locally. The full gate checks the host session.
