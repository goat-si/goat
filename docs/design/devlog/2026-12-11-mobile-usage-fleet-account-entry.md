# Mobile Usage: Account entry, machine and fleet ledgers, 1D hours, stacked Line/Bar, heatmap

## Goal

The owner asked whether tapping the account button and then Usage on the phone opens Usage. It does; this entry
brings that screen's Tokens & cost up to the web page after #5272 (fleet and hourly usage):

- Account menu > Usage opens Settings > Usage from every workspace tab (Bots, Threads, Inbox, Library), replacing
  whatever was above Home, and keeps an already open Usage page.
- A Machines picker: Connected machines (each machine the phone connects to, as before), All machines (every machine a
  connected host reaches, merged by that host) and single machines from the latest All machines answer.
- All machines lists By machine: each machine's tokens or cost for the range, or why it has none (did not answer,
  older build), and how many machines past the fan-out bound were not asked.
- Ranges 1D / 7D / 30D / All (was 24h / 7d / 30d / 90d). 1D is today by hour; 7D is the default, as on the web.
- A Line / Bar switch. Line draws the same vertical stack as the bars (each provider on the ones below it in that day
  or hour), never a running total over time. 30D and All open on the contribution calendar.

## Baseline & Audit Evidence

Baseline: origin/goat2 at 6fa4717abba (2026-12-11, #5272 and #5275 in).

- Entry point: `apps/mobile/src/features/workspace/AccountMenuPopover.tsx` already calls
  `openSettings(navigation, "SettingsUsage")`; `WorkspaceRootScreen.tsx` renders the popover over every tab. No bug
  found; a navigation-state test now pins it.
- Tokens & cost read each connected environment's v1 summary (`apps/mobile/src/state/usage.ts`), projected from
  `query_usage` by `packages/client-runtime/src/goat2/usageMethods.ts`. The phone wire never sent `machine` or
  `fleet`, the chart was bars only, and there was no calendar.

## Decisions

- **No contract change.** The phone uses the additive #5272 fields as they are: a new `goat2.scopedUsageLedger`
  session method (`packages/client-runtime/src/goat2/scopedUsageLedger.ts`) sends `query_usage` with `machine` or
  `fleet` only when `host_status.remoteUsageLedger` is true (it probes for a status when none arrived), and parses the
  answer with `@goat2/client`'s `parseScopedUsageLedgerCommandValue`. An answer without the scope report fails, so a
  host's own ledger is never shown as another machine's. `crates/goat2-host-core` and `packages/goat2-client` are
  unchanged.
- **Which host reads.** The selected, connected environments are asked in order; the first that does not answer
  unsupported is used ("Read through <host>"). An older first host does not hide a current one after it.
- **One projection.** A scoped ledger goes through the same `buildUsageSummaryFromLedgerSnapshot` and `mergeUsage` as
  a connected machine, so totals, providers, cost and models render with the existing sections. Hours and the calendar
  come from `@goat2/usage-model` (re-exported by `@goat2/client-runtime/goat2/usage-ledger`), so phone and web grade
  and fold hours the same way. Connected machines' calendar is built from their merged day totals with the same grid
  and quartiles.
- **Honest gaps.** A merged fleet with any machine on an older build sends no hours; 1D then shows the day as one
  column. A machine that did not answer or runs an older build shows a notice with Try again or All machines, never
  numbers. Connected machines on 1D use hourly buckets when a server sends them; a ledger host's summary has none, so
  its day stays one column there (use All machines or a single machine for the hourly view).
- **Narrow phones.** 30D cells (22 pt) fit a 375 pt screen; All (53 to 106 weeks) scrolls sideways and opens on the
  latest weeks. Calendar ink is the foreground token at five opacities; no hex literals.
- **No polling.** A target is read once per selection and host set, and again on pull to refresh.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_feat-mobile-usage-fleet-and-account-entry | mobile usage fleet lane | client-runtime method, mobile Usage | see PR |

## Verification Proofs

- RED first: with the new tests committed (0946eac386d) and the source reverted to the baseline, 10 behavior tests
  failed (machines picker, By machine, 1D hours, older-build and unreachable notices, ranges, stacked Line) and the new
  pure-module suites could not load; `settings-navigation.usage.test.ts` passed on the baseline (the entry worked).
- `apps/mobile`: `vp test run` 963 files, 8891 passed, 1 skipped.
- `packages/client-runtime`: `vp test run src/goat2/` 78 files, 609 passed (7 new for the scoped method).
- `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: exit 0. `pnpm run check:i18n`: 0 problems; mobile catalogs
  (`src/i18n` tests) pass with 25 new strings in 9 locales. `python3 scripts/check-layers.py --manifests`: ok.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: live iOS simulator screenshot (Agent device access off on macbookpro2; mobile unit tests passed). A live
two-machine Pen read from the phone.

## Open Gaps

- Connected machines on 1D could use ledger hours too if the summary projection carried them; today only the
  machine and fleet views do.
