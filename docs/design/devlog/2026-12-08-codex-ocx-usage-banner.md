# Codex usage banner on sessions routed through OpenCodex

## Goal
A Codex session routed through OpenCodex (ocx) or any endpoint other than OpenAI's never shows the
"Usage limit reached" banner or ring from the Codex sign-in's own limits, since ocx serves the run
from its account pool. A real run-level usage-limit failure still shows the run rate-limit banner.

## Baseline & Audit Evidence
Baseline origin/goat2 2786d14097 (2026-12-08).

- Reported (owner, 2026-12-08): banner "Usage limit reached: Weekly limit used up" on a thread ocx
  served; the message went through.
- Inferred from code at 2786d14097: the provider probe already refuses native quota on routed
  instances (`crates/goat2-engine-codex/src/probe.rs` `usage_from_snapshot`), but the session path
  emitted `EngineEvent::ProviderUsage` from `account/rateLimits/read` at open
  (`crates/goat2-engine-codex/src/engine.rs` `read_usage`) and from `account/rateLimits/updated`
  (`crates/goat2-engine-codex/src/engine/actor_notifications.rs`) whatever the route.
- Reported (coordinator, from Codex source): `account/rateLimits/read` always reads the ChatGPT
  backend; `account/rateLimits/updated` carries the limits named by the response headers, which ocx
  relays from whichever pool account served the turn. Codex itself cannot tell the route apart.
- Web: `apps/web/src/threads/StatusBanners.tsx` shows the usage banner only for a live value that is
  exhausted; an unavailable or stale snapshot shows none, and the run banner then shows on a failed
  run whose reason names a usage limit.

## Decisions
- Each session decides its own route at open: a `config/read {cwd}` (sent without `includeLayers` so
  recordings tell it from the per-start read) plus the `OPENAI_BASE_URL` its Codex process sees.
  Same rule as the probe (`routes_to_native_openai`); the env counts only where the config leaves
  the built-in provider on its default endpoint, and keeps native only for https api.openai.com or
  chatgpt.com. Limits are held until the route answers.
- Routed: the session emits `EngineEvent::ProviderUsageRouted` (unavailable, "Routed through
  <origin>") and never the sign-in's limits. The host shows a live routed reading over account limits
  other sessions report, and drops it when its session ends (`Providers::record_routed_usage`).
  Mixed routing (one project through ocx, another on OpenAI): while a routed session of the instance
  lives, every thread of that instance shows the routed reading (no pre-emptive banner on the native
  thread either; its run banner still shows on a real failure); after the last routed session ends,
  the latest account limits a native session reported show again. Chosen over last-writer-wins
  after review round 1 (P1: a native report brought the false banner back on the routed thread).
- Unreadable route: the session reports an unavailable reading and no account limits.
- GOAT 1 parity (ocx pool quota from `/api/quota-pool`, v1 `apps/server/src/usage/opencodexQuotaPool.ts`
  @98ff572b9c2) is a follow-up: it needs contract fields, an admin-token read and its own review.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_codex_ocx_usage_banner | lane OCX-USAGE | engine-codex session route, host routed usage, fakes | see PR (2026-12-08) |

## Verification Proofs
- Red first: the three new engine tests failed on the unchanged driver (it never sent the route read).
- `cargo test -p goat2-engine-codex -p goat2-host-core -p goat2-host-engines -p goat2-parity -p goat2-engine-api`
  (with `goat2-host` built for the parity runner): all passed on Linux.
- `cargo clippy` (those five crates, `--all-targets -D warnings`), `cargo fmt --all --check`,
  `cargo check --workspace --all-targets`: clean.
- NOT RUN: live check on the owner's Mac with ocx (next Nightly); macOS post-merge
  `cargo test -p 'goat2-host*'`; web tests (no web change).
- Review: Codex gpt-6.1-terra xhigh, round 1 REQUEST_CHANGES (P1 mixed routing, fixed in round-1
  commit), round 2 REQUEST_CHANGES (P1 Open Gap 1, not fixable without a per-thread usage contract);
  per the two-round rule the slice lands and Open Gap 1 goes to the owner.

## Open Gaps
1. Mixed routing after a routed session ends (review round 2 P1, owner item): the routed reading
   lives as long as the routed thread's engine session. Once that session idles out (10 min) or exits,
   the instance shows the latest account limits again; if a live native session of another project, or
   a provider probe whose cwd routes natively, recorded used-up limits, the idle routed thread shows the
   banner again until its next session opens. The global setup (`openai_base_url` in the user's Codex
   config, the reported case) is not affected: the probe records no native limits there and older
   native readings are stale. Fix: usage scoped per thread (the web picks the thread's own reading), a
   contract change for its own slice.
2. An unreadable route (review round 2 P2) reports an ordinary unavailable reading, which a later
   native report replaces while that session lives.
3. A provider settings write or sign-in drops live routed readings with the other usage of the
   instance (review round 2 P2); routed sessions report their route once, so the instance shows no
   usage until a session opened after the change reports.
4. ocx pool quota parity (GOAT 1 `opencodexQuotaPool.ts`): show the pool's windows for a routed
   instance, banner only when the pool for that provider is exhausted.
