# Usage tokens & cost: fleet ledgers, hourly view, line/bar chart, contribution heatmap

## Goal

Usage > Tokens & cost reads every machine's CLI token and cost ledger, not just the connected host's:

- Selecting a remote machine in the Fleet scope shows that machine's own totals, providers, models, sessions and
  daily/hourly buckets. Before this change the page said the logs are collected on the local host.
- All machines shows the merged ledger of every reachable machine, with a By machine list (tokens and cost per
  machine for the range) and a reason for each machine that did not answer or runs an older build.
- 1D (Today) is drawn by hour of the day, 00 to 23.
- A Line / Bar toggle switches the time series and is remembered in local storage. Lines are smoothed with
  monotone cubic interpolation, so a curve never overshoots its readings or dips below zero.
- 30D and All open on a GitHub-style contribution calendar with a five-step quartile scale.

## Baseline & Audit Evidence

Baseline: origin/goat2 at 953c069e5b (2026-12-11).

Observed while reading the code:

- The host already reads a peer's ledger over Pen 2: the `/mesh/usage` peer route
  (crates/goat2-host-ws/src/ws/peer/feeds.rs) and `PenLinks::fetch_host_usage_for_member_with_refresh`
  (crates/goat2-host-mesh/src/pen_links/usage.rs). Only the `environment.usage` MCP tool used it, with its own
  fan-out (crates/goat2-host-mcp-dispatch/src/core/mcp_ops/environment.rs).
- The WS `query_usage` frame and the web page read the local ledger only
  (crates/goat2-host-ws/src/ws/connection/dispatch_rest.rs, apps/web/src/usage/V1UsageScreen.tsx).
- `UsageLedgerBucket` carried day rows only (crates/goat2-contracts/src/usage.rs), and `by_day` had no wire bound.
- The v1 Tailwind build scans only files listed in apps/web/v1-lift-manifest.json. New seam files that use classes
  nobody else uses must be listed there, or those classes are never generated.

## Decisions

- **Additive contract (C4).** `UsageLedgerBucket.byHour` (today bucket only, at most 384 rows, keyed
  `YYYY-MM-DDTHH` in the host's zone, the same zone as `byDay`), `UsageLedgerDailyRow.sessionCount` (optional),
  `query_usage.machine` / `query_usage.fleet`, `CommandValue.usageLedgerScope` (`UsageLedgerScopeReport`: per
  machine status reporting / unreachable / unsupported, window totals, a sanitized detail, omitted count), and
  `host_status.remoteUsageLedger`. Clients send `machine`/`fleet` only when the flag is true. The client also
  refuses an answer that has no scope report, so an older host that drops the fields and answers with its own
  ledger is never shown as another machine's.
- **Single-machine failures answer ok with a status.** The page localizes "did not answer" and "older build"
  from the report, and the merged ledger never contains another machine's numbers.
- **Compact payloads only.** Peers send their aggregated wire snapshot (sessions capped at 50, `byDay` now capped
  to the latest 731 days, hours to 384 rows). The host merges server-side (`build_scoped_ledger`), so the client
  gets one ledger plus a small report. No raw log lines cross the mesh.
- **No polling.** The page reads a target once per selection and again on Refresh. The host caches each peer's
  ledger for 30 s (`PenLinks::fetch_host_usage_cached`). The fleet fan-out is bounded to 32 peers, 8 at a time,
  within 8 s (`PenLinks::fetch_fleet_usage`). The MCP `environment.usage` tool now uses the same fan-out.
- **host-core budget.** `host-core-src-lines` sat at its ceiling. The scoped logic lives in goat2-host-ports
  (`usage_scope.rs`, a `WsHost` default method); host-core only exposes `pen_links()`, and `watch_usage` /
  `usage_has_scanned` were shortened, so the net change is 0 lines.
- **Heatmap grades** use quartiles over the days with usage. One heavy day does not flatten every other day to the
  lightest step, as a share of the peak would. The calendar uses monochrome ink steps (semantic foreground with
  opacity) with neutral chrome.
- **Timezones.** Hours are folded by hour of day, so a merged fleet whose machines sit in other zones still reads
  as 24 hours. Day keys stay in each host's own zone, as before.
- **Mixed-version fleets.** When any merged machine has usage today but sends no hourly rows (an older build), the
  merged ledger sends no hours, and the page shows the day as one column. A partial hourly chart is never shown
  next to totals that cover every machine.

## Review

Independent review with Codex gpt-6.1-terra (high), two rounds:

- Round 1 at 356358b0bf: P0 0, P1 1, P2 2. P1: the per-peer ledger cache answered before the enabled, binding,
  identity-alert and member-incarnation checks, so a disabled, flagged or rejoined machine could still read as
  reporting for up to 30 s. Fixed with a RED-first test (`cached_peer_usage_is_refused_once_the_machine_is_disabled_flagged_or_rejoined`
  failed before the fix and passes after). The cache now stores the member incarnation, re-validates it on every
  hit, and caches only when the incarnation is unchanged after the read. P2s fixed with tests: a merge with an older
  host now drops partial hours, and the scoped hook keeps answers per target behind a newest-request sequence.
- Round 2 at 9a3a29c81d: P0 0, P1 0, P2 0, P3 0.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_feat-usage-fleet-hourly-heatmap | usage fleet heatmap lane | contracts, host fan-out, web UI | see PR |

## Verification Proofs

Run on this branch (lidge):

- `cargo test -p goat2-contracts --test generated --test usage_ledger_contract --test fleet_usage_contract --test roundtrip`: pass (new additive-field and scoped-frame round trips).
- `cargo test -p goat2-host-engines usage_ledger`: 77 passed (hourly rows on today only, local-zone keys, distinct session counts, fleet merge of hours/sessions, 731-day cap, scope report order/bounds/pass-through, partial-hours merge). `cargo test -p goat2-host-mesh usage`: 3 passed, including the cache incarnation test.
- `cargo test -p goat2-host-ws usage`: pass, including `scoped_query_usage_reports_the_machines_its_ledger_covers` (fleet, own machine, unreachable peer, machine+fleet refused, plain query unchanged).
- `cargo clippy --all-targets -p goat2-contracts -p goat2-host-engines -p goat2-host-core -p goat2-host-ws -p goat2-host-ports -p goat2-host-mesh -p goat2-host-mcp-dispatch -p goat2-host-cli -- -D warnings`: clean. `cargo fmt --all --check`: clean.
- `pnpm --filter @goat2/web typecheck`, usage-model, goat2-client and client-runtime `tsc`: clean.
- Vitest: apps/web src/usage (88 tests), src/host/usageLedger.test.ts, packages/usage-model (60), packages/goat2-client (1960 + new scoped tests): pass.
- `node scripts/check-ratchets.ts`: no FAIL (host-core-src-lines at ceiling, react-effect-hooks unchanged). `node scripts/check-web-i18n.ts`: 9 languages, 0 missing. `python3 scripts/check-layers.py --manifests`: ok. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Playwright `apps/web/e2e/usage-tokens-fleet.spec.ts` (fake host scene): 4 passed, light + dark screenshots of the remote machine by hour (bar, smoothed line) and the 30D / All heatmaps of the merged fleet.

NOT RUN: a live two-machine Pen 2 read (the fake host and the WS test host without Pen links stand in for it); the full `cargo test --workspace`; the GOAT built-in browser preview (no GOAT desktop on the build machine, so `openTab` got no answer).

## Open Gaps

- A live mesh run with two real hosts should confirm the peer cache and fan-out timings under load.
- `byHour` covers the host's current local day. A rolling "last 24 hours" view would need hours from the
  previous day too.
