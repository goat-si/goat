# MOB-5: both native apps validate GenUI cards and read charts only in the Rust core

## Goal
Delete the hand-written Swift and Kotlin copies of the GenUI card validator and the `chart-json` parser, and use
`rich_validate_genui_card_json` and `rich_parse_chart_json` (`crates/goat2-client-ffi/src/wire_rich_ffi.rs`) for every card and chart.

## Baseline & Audit Evidence
- Base: `eb3f919bda` on `goat2` (contains #7941, #7983 and #7992).
- Observed in the code: shipped builds already asked Rust first. The Swift and Kotlin copies ran in builds without the core, with three
  exceptions in shipped builds, listed below.
- The rules are in `crates/goat2-client-rich` and `crates/goat2-contracts/src/genui`, not in `goat2-client-core`.

| App behaviour | Difference found | Handling |
|---|---|---|
| iOS KPI and table charts | Rust had no such kinds, so Swift parsed them after Rust refused | moved to `chart/extension.rs` |
| iOS chart `format` (`percent`, `usd`) | Rust dropped it, so Swift read the raw JSON again | field of the Rust spec and of each KPI item |
| Android decoding of an accepted card | ran the whole Kotlin validator over the answer of Rust | `GenUiCardDecoder.kt`, which only maps fields and fails closed |
| Kind names `stacked`, `grouped`, `stackedBar`, `groupedBar`, `horizontalBar` | only Swift knew them, so shipped iOS showed the source | added to Rust |
| Series `points` outside scatter, numbers in `data`, `{label, value}` entries, `yKey` of a series, `color` with `data` | same | added to Rust |
| Repeated keys, `null` collections, wrong field types | the ports kept the last key, refused `null` and had their own codes | the Rust answer counts, as in shipped builds: `duplicate_key`, accepted, `invalid_schema` |
| Text cut inside an emoji (Android) | the bindings throw on half a surrogate pair, and nothing caught it | the adapter answers as if Rust refused |

## Decisions
Made by the lane.

- Without the core every card and chart is refused, so the app shows its source. A streaming card shows its skeleton. Nothing throws.
- Rust sends table cells and KPI values with their type. The app formats numbers and translates yes, no and the names Rust gives to
  metrics and columns without one, as it already does for `Series 1`.
- Android has no view for KPI and table charts. They stay their source there, as before.
- The path and identifier checks stay in both apps. A card is validated before its templates are filled in, so the final path is
  checked again.
- `GenUiJsonReader.kt` stays without the bookkeeping for the validator. It reads answers of the core and messages of visuals.
- `GenUiJSON.swift` is deleted too. Only the fallback used it.
- Tests that parse are named in `apps/mobile-ios/Tests/rust-list-tests.txt` and `rustListTestPatterns`. Suites that repeated Rust tests
  are deleted. The checks of every field and limit (`GenUiBoundsAndEgressTest`) and the random input (`GenUiHostileInputTests`) stay and
  run with Rust.

## Review
- Plan audit by gemini-4-hydrogen at high effort: GO-WITH-FIXES with two blocking points, both taken. The test lists had missed the
  view suites, and the plan did not say how a KPI item keeps its `format`.
- Review of `d6d077b296` by the same model at high effort: GO-WITH-FIXES with two blocking points, both the test list of Android. One
  entry stood in the wrong list and one chart test was missing. It found no gap in the card rules and mapped every deleted test to a
  test that stays. Its two notes, sorted table columns in a workspace build and `Metric -1` as a name, are fixed.

## Verification
The counts of the final commit are in the pull request.

- iOS without the core as in `native-ios.yml`, and with the core only `rust-list-tests.txt`.
- iOS, whole package with the core, compared with the same run of the base: the base fails 28 tests there, 6 of them because they asserted
  the old GenUI and chart answers. No new failure.
- Android on lidge without the library, and with it only `rustListTestPatterns`, compared with the base.
- `cargo test` and Clippy of `goat2-client-rich` and `goat2-client-ffi`, `check-discipline`, `check:ratchets`, `check-layers`.
- NOT RUN: the three `Build26NewTaskListInboxTests.testALinkIn...` tests. They click in a real window and hang on this Mac, on the base too.
- NOT RUN: a paired simulator or emulator. The screenshots are headless renders of the real card and chart views.

## Open
- `native-ios.yml` and `native-android.yml` do not start for a change that touches only `crates/goat2-client-rich` or
  `crates/goat2-contracts/src/genui`. Found by the plan audit, outside this change.
- A chart without `valueKey` takes the first numeric field in alphabetical order in Rust and in the order of the document on the web.
  Shipped apps did that before this change.
