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
- **One projection, host windows.** A scoped ledger goes through the same `buildUsageSummaryFromLedgerSnapshot` and
  `mergeUsage` as a connected machine, so totals, providers, cost and models render with the existing sections. It
  projects the host's own window for the range (today, week7d, month30d, all), never re-cut by the phone's dates,
  which can sit on the other side of midnight. Totals come from the window's model rows, so All counts all time even
  past the 731 day rows a host keeps; the chart and calendar use the day rows, as on the web page. Hours and the calendar
  come from `@goat2/usage-model` (re-exported by `@goat2/client-runtime/goat2/usage-ledger`), so phone and web grade
  and fold hours the same way. Connected machines' calendar is built from their merged day totals with the same grid
  and quartiles.
- **Honest gaps.** A merged fleet with any machine on an older build sends no hours; 1D then shows the day as one
  column. A machine that did not answer or runs an older build shows a notice with Try again or All machines, never
  numbers. Connected machines on 1D use hourly buckets when a server sends them; a ledger host's summary has none, so
  its day stays one column there (use All machines or a single machine for the hourly view).
- **Connected machines, All and 1D.** All asks for everything (from 2000-01-01), so older servers scan their whole
  history. A ledger host whose kept day rows miss older usage says so in its source note ("older usage is not in these
  totals"). On 1D the chart uses hours only when they add up to the day totals; one days-only server keeps the day as
  one column.
- **Long ranges.** A chart longer than 120 columns adds days up into equal groups ending on the last day.
- **Narrow phones.** 30D cells (22 pt) fit a 375 pt screen; All (53 to 106 weeks) scrolls sideways and opens on the
  latest weeks. Calendar ink is the foreground token at five opacities; no hex literals.
- **No polling, no stale numbers.** A target is read once per selection and host set, and again on pull to refresh.
  Selecting a target again reads it afresh and shows loading, never its earlier answer. The host status probe is
  bounded (5 s); a silent host reads as failed, not as an older build.

## Review

Independent review with Codex gpt-6.1-terra (high):

- Round 1 at 0ab41eead09: BLOCK, P1 2, P2 4. P1: All totals stopped at 731 days in the scoped view and connected
  servers were asked for 731 days only; connected 1D drew an hourly chart when any one server had hours. P2: phone
  dates cut host-local windows; All drew up to 731 bar columns; the status probe had no deadline; a re-selected target
  showed cached numbers. All six fixed with tests that fail on the round 1 source (all-time totals, cross-midnight
  windows, mixed hourly servers, column grouping, re-entry loading, bounded probe with TestClock, truncation note).
  Not taken here: the web page's provider filter and price overrides on Tokens & cost (`apps/web/src/usage/V1UsageScreen.tsx`).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_feat-mobile-usage-fleet-and-account-entry | mobile usage fleet lane | client-runtime method, mobile Usage | see PR |

## Verification Proofs

- RED first: with the new tests committed (0946eac386d) and the source reverted to the baseline, 10 behavior tests
  failed (machines picker, By machine, 1D hours, older-build and unreachable notices, ranges, stacked Line) and the new
  pure-module suites could not load; `settings-navigation.usage.test.ts` passed on the baseline (the entry worked).
- `apps/mobile`: `vp test run` 963 files, 8897 passed, 1 skipped (after the round 1 fixes).
- `packages/client-runtime`: `vp test run src/goat2/` 79 files, 612 passed (scoped method and all-time note).
- `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: exit 0. `pnpm run check:i18n`: 0 problems; mobile catalogs
  (`src/i18n` tests) pass with 25 new strings in 9 locales. `python3 scripts/check-layers.py --manifests`: ok.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: live iOS simulator screenshot (Agent device access off on macbookpro2; mobile unit tests passed). A live
two-machine Pen read from the phone.

## Open Gaps

- Connected machines on 1D could use ledger hours too if the summary projection carried them; today only the
  machine and fleet views do.
- Connected machines' All can exceed a ledger host's 731 kept day rows only through All machines or a single machine
  (the connected view says so instead).
- Provider filter and model price overrides on Tokens & cost exist on the web page only.
