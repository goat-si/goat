# goat2_ts_p6_usage_reconcile: Usage page totals that reconcile (Part 6 done condition #6)

Audit 2026-12-05 at origin/goat2 41ecd20ce71 said PARTIAL. This lane checks the Usage page against GOAT 1 at
`916b5ccc1b2` (v1 below) for the three places a number can come from (GOAT-run turns, the provider CLI history the
host reads, live ProviderUsage quotas) and the same turn or account seen from two of them. No owner decisions: each
choice follows v1 (file:line) or a written GOAT 2 decision, named in the row.

## How GOAT 1 reconciles

- Tokens and cost come from one source only: the CLI history each provider already keeps. GOAT does not count its own
  turns a second time (v1 `apps/server/src/usage/UsageService.ts:96-102` `readSummary`; `docs/user/usage.md:19`
  "Totals depend on the history available on each server"). GOAT-run turn usage (`CodexTurnTokenUsage.ts`,
  `ClaudeTurnTokenUsage.ts`) feeds the thread's context display; the orchestration DB is read only to learn a Codex
  turn's speed tier, and a native turn id that two GOAT turns claim stays ambiguous (`CodexUsageHistory.ts:91-95`).
  GOAT 2 PRD `part6/usage.md:51` says the same: GOAT 2 never re-records usage; the Part 2 token usage is for the
  current turn.
- The same record in two transcript files counts once: Claude copies records into resumed and forked transcripts
  (`usageAggregation.ts:256-318`, key `usageServiceSupport.ts:78`, `:354`); Codex forks copy parent history in a
  burst that is skipped (`provider/Drivers/codexUsage.ts:183-205`).
- The same history directory reached from two environments counts once (`packages/shared/src/usageMerge.ts:112-141`,
  `:160-203` `duplicateSources`; `docs/user/usage.md:48`).
- While no environment has answered the page shows loading, never another source (`apps/web/src/state/usage.ts:216`,
  `:243-254`); a failed read says "This environment could not report usage." (`:79`).
- Limits: every number is quota left as the provider reports it (`docs/user/usage.md:129`); the producer's
  `exhausted` verdict wins over the percentage and a passed reset clears it (`packages/shared/src/quotaVerdict.ts:47-52`).
  A reading older than 5 minutes counts as no reading unless it proves exhaustion (`quotaVerdict.ts:17`, `:57-69`;
  `usageLimitsBoard.ts:105-141`; `docs/user/usage.md:143`). The same account (driver + e-mail, else credential
  fingerprint, `packages/shared/src/usageAccounts.ts:3-13`) seen through several logins appears once with the fresher
  reading (`usageLimits.ts:168-240`, fresher at `:210`) and names its other paths, "Also via ..."
  (`usageLimitsBoard.ts:222-240`, `apps/web/src/components/usage/UsageLimitsPooled.tsx:94`; `docs/user/usage.md:149`).
  Opening Limits refreshes automatically, at most once per 5 minutes per environment
  (`apps/web/src/components/usage/UsagePage.tsx:252-270`, `:324-331`; `packages/client-runtime/src/state/usage.ts:79-105`;
  `docs/user/usage.md:158`).

## Gaps and verdicts

| # | What a person sees | GOAT 2 before this lane | Fix | Verdict |
|---|---|---|---|---|
| U1 | Token and cost totals come from the CLI history only; GOAT-run turns are never added on top | With no ledger snapshot yet (scan still running) or when the host could not report, the page summed the cards' `contextUsage` instead (`V1UsageScreen.tsx:184-191`), so the first numbers came from another source and jumped when the ledger arrived | TS: ledger only; "Reading usage history…" while it loads, "This machine could not report usage." when the host refuses (v1 `state/usage.ts:79`, `:216`) | DONE (S1) |
| U2 | A GOAT thread's own turns show under its title in Top threads, counted once | Ledger sessions are keyed by the provider's session id; the join looked the id up as a GOAT thread id (`packages/usage-model/src/ledger.ts:246`), so every GOAT-run session showed as "CLI session" with a raw id | TS: join through the card's `engineRef` (last engine session: Codex thread id, Claude session id; driver must match); an id two cards claim stays unjoined (v1 `CodexUsageHistory.ts:91-95`). PRD `part6/usage.md:54` (v1 has no Top threads) | DONE (S1) |
| U3 | The same turn in two transcript files counts once | Already in the host: Claude `message.id`+`requestId` key and Codex fork-copy suppression, ported from v1 (`usage_ledger/scanner.rs:1870-1980`, `:2173`; tests `usage_ledger/tests.rs` `resumed_claude_transcript_deduplicates_across_files_and_survives_original_deletion`, `forked_and_subagent_codex_rollouts_suppress_copied_burst_and_keep_child_session_id`) | none | DONE (host) |
| U4 | Remaining = what the provider reports; its `exhausted` verdict wins | `limits.ts` `isWindowExhaustedNow` and the lifted `remainingPercent` already match v1 | none | DONE |
| U5 | One row per account, naming the other logins | One section per provider instance: the same account under two instances showed twice | TS: merge by driver + e-mail, fresher reading wins, "Also via <instance>" | DONE (S2) |
| U6 | A reading older than 5 minutes is no reading | Any age showed as live unless the host said stale or every reset had passed | TS: v1 freshness rule; such a section shows "No current reading" | DONE (S2) |
| U7 | Opening Remaining refreshes limits, at most every 5 minutes | Only the Refresh button refreshed | TS: lifted `refreshUsageLimits(…, automatic)` (`packages/v1/client-runtime/src/state/usage.ts:79`), ported to `usage/limitsRefresh.ts` | DONE (S2) |
| U8 | Pi, OMO and Muse history counted | v1 reads them (`apps/server/src/usage/usageTestFormats.ts:11-20`, `packages/provider-pi/src/server/usage.ts`, `packages/provider-muse/src/server/usage.ts`); the GOAT 2 ledger has no scanner for them (`UsageLedgerProvider` in `crates/goat2-contracts/src/usage.rs`) | Rust: missing sources (Pi, OMO; Muse needs its CLI to name its home) | READY to Desk B (branch `goat2_ts_p6_usage_reconcile_host`) |
| U9 | Composer quota ring shows the same number | Owner removed the composer quota ring (`docs/DECISIONS.md:178-180`, 2026-11-30); the Settings › Providers usage section reads the same `ProviderWireUsage` | none | N/A |
| U10 | Other machines' usage merged | v1 merges every connected environment by default; GOAT 2 PRD `part6/usage.md:52` decides "this machine by default" (other machines later, from summaries their hosts compute) | not in this condition's sources | OUT OF SCOPE |

## Proof

- Checked-in fixture `apps/web/src/v1/seam/goat2/usage/usageReconcile.fixture.json`: two GOAT threads whose turns
  arrive both as card `contextUsage` and as CLI history sessions, plus one terminal-only CLI session. Totals must equal
  the history alone.
- Screen tests of what a person sees (header totals, Top threads rows, loading and failure text, limits rows).

## Slices

| Slice | What | Landed |
|---|---|---|
| S0 | this gap list | `0ac48ac7581` |
| S1 | U1, U2, reconcile fixture | `dffb53ec57c` (light check gpt-6.1-terra xhigh APPROVE @ `7268da7c37c`) |
| S2 | U5, U6, U7; S1 review P2s fixed forward: the join uses only the validated engine-session index (a session id that equals a card key proves nothing), a feed failure after an answer keeps the last totals and says they are not current (v1 `state/usage.ts:73-80`), the client checks every ledger row before accepting a snapshot | `0f8a3d2ffcf` (light check APPROVE @ `fc32c17e3a4`) |
| S3 | S2 light-check P2s fixed forward: reading age is judged when Remaining is shown and after every check, failed ones too (v1 `UsagePage.tsx:248-270`; v1 does not tick on a timer either, so neither does GOAT 2), and a missing or unreadable check time never beats a real one when two instances merge | `1f6b37f11da` (fix-forward, no review) |
| S4 | U8 (Rust): ledger reads Pi and OMO session history; `UsageLedgerProvider` gains `pi`, `omo` | READY to Desk B: `goat2_ts_p6_usage_reconcile_host` @ `685e2bcd3cf` (gpt-6.1-terra xhigh APPROVE) |

## Left open (lane closed 2026-12-05, owner wind-down)

- U8 review P2/P3, fix forward: GOAT 1 resolves relative `PI_CODING_AGENT_*` / `OMO_CODING_AGENT_*` paths against the
  working directory (the slice ignores them); GOAT 1 also scans a Pi instance's launch `--session-dir`
  (`packages/provider-pi/src/server/usage.ts:154-211`); the dedupe key should encode the tuple unambiguously
  (`:112-113`). Muse history is not read (GOAT 1 asks the Muse CLI for its home).
- U10: other machines' usage stays out (PRD `part6/usage.md:52`: this machine by default).
- Top threads join through the card's last engine session only: a thread that changed provider or session shows its
  earlier sessions as CLI sessions.
