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
