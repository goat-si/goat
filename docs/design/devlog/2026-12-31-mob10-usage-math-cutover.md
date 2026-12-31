# MOB-10: both native apps read Usage payloads and draw Usage charts with the Rust core

## Goal
Delete the Swift and Kotlin copies of the `query_usage` parsers, of the merge over computers, and of the window, column and calendar math.
Rust reads and calculates. The apps ask the host, name days and hours in the language of the phone, and draw.

## Baseline & Audit Evidence
Base: `b52ce2dfea` on `goat2`.

The reference for the chart rules is `usageChartData.ts`, `ledger/usageRange.ts` and `usageHeatmapLayout.ts` of the archived React Native app
(tag `archive-rn-mobile-legacy-20261223`), and `packages/usage-model/src/ledgerTimeline.ts` of the web. iOS ported them. Android differs in several places.

| Rule | iOS | Android | Rust today | Handling |
|---|---|---|---|---|
| One computer's ledger | Rust, then a full Swift parser when Rust gives nothing, also in shipped builds | Rust, then a full Kotlin parser | yes | the parsers go |
| `usageLedgerScope` machines and `omittedMachines` | Swift | Kotlin, takes `true` and negative numbers | yes, strict | Rust |
| Host that ignores `fleet: true` | "older build" | shows the host's own usage as the fleet's | unsupported | Rust |
| Machine that did not answer | "didn't answer" | a ledger of zeros | unreachable | Rust |
| Several hubs: order, overlap, better row, omitted count | Swift | asks one hub | `usage_aggregate_fleet_with_collapse` | Rust on both, and Android asks every connected hub that knows other computers |
| One relayed computer | asks the hub that knows it | asks the active host | `usage_parse_peer_scoped_payload`, `usage_parse_direct_machine_payload` | Rust, and Android asks the hub that knows it |
| Merge over computers | Swift | Kotlin | `usage_aggregate_fleet_json` | Rust |
| A model without a known price | the screen can say "Unpriced", but every parser reads 0 | the same | 0 | the web's rule (`priceLedgerAggregate`): no priced event and no cost is no price |
| Days of a range | Swift | Kotlin | missing | new `usage_range_days` |
| Hours of 1D | matched as UTC instants | never match, the texts differ | names the host's local hour as UTC | the web's rule: 24 columns, added up by the hour on the clock of each computer |
| When 1D shows hours | hours add up to the days, or there are no days | any hour has usage | missing | the first rule |
| Idle days of All, groups of at most 120 columns | the reference | the same result | missing | Rust |
| Height of a column | known providers | everything in the bucket | missing | everything in the bucket, as the headline. Bands stay the known providers |
| Calendar of All | 53 to 106 weeks | from the first shown column | missing | the reference |
| Shades of the calendar | share of active days at or below | interpolated quartiles, one value gives the darkest shade | missing | the reference |
| Month names of the calendar | the first one gives way to a full month | first come, first kept | missing | the reference |
| Stacked bands, height of the scale | Swift, Swift Charts | Kotlin | missing | Rust |
| Order and share of providers and models | by the metric, then the name | by the metric, then the other metric | tokens only | by the metric, then the other one. A tie follows the display order of providers and the name of the model |
| Names of providers | Rust, Swift table without the core | Kotlin table without `claude_code` and seven more | yes | Rust. Without the core only the ids are known |
| First day of All | `2000-01-01` | `2000-01-01` in requests, `1970-01-01` in two others | `1970-01-01` and a second constant | one constant, `2000-01-01`. A window that starts there or earlier is all time |
| Seven days in the thread status sheet | - | seven times 24 hours, wrong after a clock change | - | `usage_range_days` |
| Reset countdown, even pace, widget link | Rust, Swift copy without the core | Rust and Kotlin copies, even pace only in Kotlin | yes, but the link check refused `goat2-native-preview` | Rust, with that scheme |

## Decisions
Made by the lane.

- New `domains/usage_queue/usage_series.rs` with the exports `usage_range_days` and `usage_project_series_json` in `domains_parity_ffi/usage_queue.rs`,
  beside the ledger export. In `usage_omitted_ffi.rs` each new export needs a line in the binding gate of `build.gradle.kts`, a part of the file that
  belonged to pull request #8036, open at that time.
  One call merges the computers and gives totals, rows, columns, bands and the calendar, so both apps draw the same numbers.
- The core has no time zone database, so the app passes the date of today. The host writes hours without a zone (`2026-12-31T10`), so there is no
  instant to compare. Rust no longer adds `:00:00.000Z` to them. The instants of the 1D window go, because no request ever sent them.
- The answer is JSON, as the other calls of this domain. One call with five computers and 731 days each takes 16 to 20 ms on an M-series Mac
  (Swift debug build, release core), longer than a frame. So both view models ask in the background when the computers, the range or the day
  change, and keep the answer for both metrics. Changing the metric or drawing never calls Rust. A first load shows the new numbers and the
  chart together.
- The caller passes only the computers that count: selected, readable, on the same contract, with a summary.
- An hour is a column named `00` to `23`. The apps turn it into a label. Demo data uses the hour keys of a host.
- Native stays: names of days, hours and months, number formats, sizes of the calendar cells, which computers count, and the choice of tabs.
- Cost by type and by speed stays native. No host sends it, only demo data has it, and the two sums are a few lines.
- Limits of accounts stay native: the `providers` frame, the pooling of accounts, the widget rows and the texts of folded machines. No host
  puts limits into the ledger (`UsageLedgerSnapshot` has no such field), so Android has none to read there. `ModelSwitchOptionsSanitizer.kt` belongs to the composer and is not touched.
- Kotlin's `RustWave2UsageAndQueueOpsHandle` goes, the adapter keeps names, countdown and link. No screen reads what it stores, and its copy without the core invents numbers.
- Without the core: no ledger, no machines, no columns, and a window of today.

Visible on both: 1D shows 24 hours at the right place in every time zone, and a model without a price says so.
Visible on Android: All opens a calendar of at least 53 weeks at the newest week, shades change, a machine that did not answer
says so, an old host no longer shows its own usage as the usage of all machines, All machines adds up every connected hub, and cache savings of a
ledger are shown (they were always $0.00).
Visible on iOS: a provider without usage has no row, shares are parts of the headline (also when a host names a provider this version does not
know, whose part is drawn in the border color), and All machines leaves out computers that may not be read, as the other scopes do.

## Review
Plan audit by gemini-4-hydrogen at high effort, round 1: NO-GO. It found the local hours, the price rule, and that the first plan did not say how
often a screen may call Rust. All three are in the tables above.
Round 2: GO-WITH-FIXES. Fixed: nullable price in both decoders, one first day of All, the measurement above, hour labels, Android demo hours,
direct, relayed and multi-hub answers on Android, the status sheet, the tie rule and the scale on iOS. Kept with a reason: widget rows and
limits of the `providers` frame (above).

Review before the pull request by gemini-4-hydrogen at high effort: NO-GO. Fixed: the fleet question skipped hubs whose computers are online
(now with a test over two hubs), a test that named a gate which is not there, a series of an older choice on iOS, the bar of unknown providers, and the
list of visible changes. Kept: on Android the old chart stays for the few milliseconds until the new one is there, instead of a loading text.

## Tests
Cases of deleted Swift and Kotlin math went, because the inline tests of `usage_series.rs`, `usage_ledger.rs` and `usage_omitted/tests.rs` cover the same rules.
Moved to the runs with the Rust core: see the added names in `rust-list-tests.txt` and `rustListTestPatterns`.


