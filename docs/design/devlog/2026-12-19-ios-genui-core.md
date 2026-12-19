# iOS GenUI core module (S7, R16-01)

RN pins: `origin/goat2` `5f774cf45e` (GenUI from `e9e35007f2`, #6416). Native base: `goat2_native_ios_trunk` `199585f9311`.

Part 1 of 2: the pure Swift module under `apps/mobile-ios/Sources/Features/GenUi/`, Foundation only (no SwiftUI, UIKit or WebKit).
It takes no web view pool slot and renders nothing. Part 2 adds the card surface, the node views, the thread hookup and the strings.

## Ported

| Native | RN / contract |
|---|---|
| `GenUiSpec.swift` | `@goat2/contracts-rs` GenUI types: 22 nodes, 5 bindings, 8 intents, state values |
| `GenUiValidator.swift`, `+Nodes`, `+Content` | `packages/goat2-client/src/genui/validate.ts` (all of it, with RN's codes and messages) |
| `GenUiRuntime.swift` | `packages/goat2-client/src/genui/runtime.ts` (state, reducer, 3-pass bindings, interpolation, 8 intents) |
| `GenUiFence.swift` | the GenUI half of `apps/mobile/src/features/threads/liveVisualBlocks.ts` and `parseLiveVisualFenceMeta` |

The fold budget across `<details>` (`assistantMarkdownGenUi.ts`) goes with the renderer hookup in part 2, where the native fold
parser lives. Every non-GenUI fence (live-html, chart-json, code) is skipped whole, which gives the same GenUI result as RN's splitter.

## Native rules
- A JSON boolean arrives as an NSNumber that is a CFBoolean; it never passes as a number or an integer (`testABooleanIsNeverANumber`).
- Lengths are UTF-16 units where RN uses `.length`; card and message caps are UTF-8 bytes.
- `Number(...)` coercion in `sum`, `gt` and `lt` follows JavaScript for the values a card holds, including empty text as 0 and
  hex, octal and binary prefixes.
- `resolve` returns nil for an `open_file` path that fails the check; RN's would throw. Validated specs cannot reach that case.
- Numbers print as JavaScript's `String(number)` (ECMAScript Number::toString) from Swift's shortest round-trip digits, so any
  finite value a card holds prints without a fixed-width integer conversion; NaN and Infinity print as nothing, as RN's
  `formatStateScalar` does.
- String equality in `equals`, `not_equals` and the `equals` computed op compares UTF-16 code units, as JavaScript `===` does.
- A `join` result stops at 8,192 UTF-16 units while it is built. This is a deliberate difference from RN (`runtime.ts:129-133`,
  `210-215` have no bound): 128 chained joins of 16 sources each grow a card under 64 KiB to 16^128 times its start in RN, which
  hangs or exhausts memory on the main thread. Every visible use of a value is cut to 8,192 units by interpolation anyway, so a
  card only sees the difference when it compares or submits a joined value longer than that.

## Where RN's TypeScript and the Rust contract differ

Coordinator ruling: compare with ASCII-only lowercasing, never a Unicode or locale-aware fold, and the contract wins where the two
differ. Native applies that as "refuse what either refuses", except where RN's refusal comes only from its Unicode fold.

| Check | RN `validate.ts` | Contract `validate.rs` | Native |
|---|---|---|---|
| Case folding for markers, hosts, schemes, forbidden keys, fence tags | `toLowerCase()` (:130,137) | `to_ascii_lowercase` (:125) | ASCII only (`GenUiValidator.asciiLowercased`) |
| Protocol-relative host | regex: boundary `\s`, `(`, quotes, `=`; host then `:`, `/` or end (:137) | ASCII boundary set, ASCII host scan (:79-110) | contract scan with the boundary widened to every JavaScript `\s` character (NBSP, U+2028, U+3000 and the rest); it refuses everything the regex refuses plus `//a.b c`, `//.x`, `//[::1]x`, `//a..b`, and `//localhost` followed by U+0130 or U+212A. `//\u{212A}.example/` is accepted, as by the contract: RN refuses it only through its fold to `k` |
| Substring, prefix and segment checks | UTF-16 code units | bytes | UTF-8 bytes; Swift's String `contains`, `hasPrefix` and `split` compare graphemes, so `http://` + U+0301 or `/` + U+0301 slipped past them before review round 3 |
| `open_file` path length | 512 UTF-16 units (:168) | 512 UTF-8 bytes (:153) | both (UTF-8 is never shorter) |
| `open_file` URI scheme | any `scheme:` refused (:180) | only `file:` | RN's refusal kept, on ASCII-lowercased text, so `\u{212A}:x` (refused by RN only through its fold) is accepted, as by the contract |
| String length | 4,096 UTF-16 units | 4,096 Unicode scalars (:115) | scalars, the contract (parity pass 18 P18G-08) |
| Integer fields (`version`, `columns`, `level`, `line`) | `Number.isInteger`, so `1.0` and `1e0` pass | integer literals only (serde u8/u32) | integer literals only (P18G-05) |
| `initialState`, `bindings`, `intents` set to `null` | treated as absent | refused (`default`, not `Option`) | refused (P18G-06); RN's "accepts null optional fields" case keeps its other nulls |
| Duplicate keys | last wins everywhere | a struct refuses a duplicated field; the two maps keep the last | as the contract (P18G-07); native also refuses a duplicated unknown field of a struct, which serde ignores |
| Nesting | none | 128 | 128 |

Conformance: `GenUiContractGoldenTests` reads the four contract fixtures (`crates/goat2-contracts/tests/fixtures/genui_*/basic.json`)
from the repository, parses each, encodes the model back with a test-only wire encoder and compares it with the golden JSON, then
parses the encoding again (the serde round trip of `validates_and_roundtrips_all_22_nodes_5_bindings_8_intents`), for both
all-features cards as well.

## No input traps

Three SIGTRAP reports on this Mac came from the round-1 red runs: `numberText`'s Int64 conversion and the CRLF `removeLast`, both
real traps on card input, both fixed above. `GenUiHostileInputTests` feeds empty, every truncated prefix of both all-features cards
(settled and streaming), 60,000-deep arrays, a 1,000-level node tree, huge and fractional numbers in every integer field, invalid
UTF-8, extreme state values through every intent, and 8,000 generated fence and card strings from a fixed seed; each answers with a
rejection or a fallback. The remaining force unwraps on input paths were removed; the only `try!` left build constant regexes.

## Review round 3 (head `ccf74bf1e8d`, FAIL: 3 P1)

| Finding | Red result before the fix | Fix |
|---|---|---|
| P1 a marker followed by a combining mark passed (`http://` + U+0301, `<script` + U+0301) | `testACombiningMarkCannotHideAMarkerOrAPathPart`: 4 markers accepted | markers searched in ASCII-lowercased UTF-8 bytes |
| P1 `/` + U+0301, `a/%2f` + U+0301, `a/../` + U+0301 passed the path check | 8 paths accepted | prefix, escape, scheme, drive and segment checks on bytes, as validate.rs does |
| P1 a host after NBSP or VT passed (RN's `\s` refuses it) | `testAHostAfterAnyJavaScriptWhitespaceIsRefused`: 12 failures | boundary widened to JavaScript whitespace |

The marker and path cases predate round 3: they were in the first port. Also fixed by scalar: a backtick with a combining mark in
a fence info string (RN refuses the fence) and in the fallback fence's backtick run.

## Review round 4 (head `5beccca4e36`, PASS: no P0 or P1, 2 P2 fixed in this head)

| Finding | Red result before the fix | Fix |
|---|---|---|
| P2 Swift String dictionary keys compare canonically: a `state` + U+212A + `ey` key was read as `stateKey`, and `{"\u{212A}":1,"K":2}` merged into one valid key | `testJSONKeysMatchExactlyAndCollidingKeysDoNotTrap`: 2 failures (colliding keys did not trap) | `GenUiValidator.exactKeys` rebuilds every object with its keys as sent; a non-ASCII key becomes a placeholder no lookup finds and identifier validation refuses; values deeper than 64 levels become null so the walk cannot exhaust the stack |
| P2 Foundation's whitespace set (U+0085 in, U+FEFF out) in the fence info string | `testFenceTagsFoldASCIICaseOnly`: 2 failures | JavaScript `trim` and `\s` (`GenUiValidator.jsTrimmed`, `isJavaScriptWhitespace`) in the fence tag, title meta, the card payload, truthiness and `Number()` |

The truthiness and `Number()` assertions were added with the fix commit, so they were not seen failing.

## Parity pass 18 P0 (P18G-01): fence scanning hang

`GenUiFence.fenceOpen` was the ICU regex `^ {0,3}(\`{3,}|~{3,})([^\r\n]*)$`, run on every line of any reply that mentions genui.
A run of N backticks or tildes followed by `\r` and another character backtracks about N²/2 times. Measured on this Mac with
`swiftc -O`: 5,000 / 10,000 / 20,000 backticks took 1.1 s / 4.5 s / 18.6 s.

The module now has no regular expressions. Each is a hand scan that reads every UTF-16 unit of a line a bounded number of times:

| Was | Now | Parity notes |
|---|---|---|
| `fenceOpen` | `GenUiFence.openingFence` | refuses `\r` or `\n` anywhere after the fence run, as JavaScript's `$` does; ICU's `$` also matched before a final `\r`, so `\`\`\`genui\r\r` opened a card natively and not in RN |
| `quickCheck` (ICU case-insensitive) | ASCII-lowercased byte search | |
| `titleMeta` | `GenUiFence.title(fromMeta:)` scan | JavaScript `\s` for the boundary and the bare value (ICU's `\s` includes U+0085 and leaves out U+FEFF) |
| `templateKey` | scan in `GenUiRuntime.interpolate` | JavaScript `\s`; a key run over 64 never matches, a miss resumes at the next unit as `String.replace` with `/g` does |

Tests: `testFenceScanningIsLinearOnALongFenceRunWithAnInnerCarriageReturn` (200,000 backticks and tildes, `\r`, `x`, in a
message that mentions genui; an injected `ScanCounter` bounds the work by 4 × the UTF-16 length + 64, no wall clock),
`testAnOpeningLineWithAnInnerCarriageReturnIsNotAFence`, `testTitleMetaUsesJavaScriptWhitespace` and the template cases in
`testInterpolation`. Red: the counter test failed to compile against the old API; the other three failed 5 assertions on
the old regex path (the 200,000-unit case was not run on it, since it would take minutes).

Other patterns over reply text, timed the same way. Linear: RN's title pattern in `ThreadRichFenceRoute.fenceTitle` and
`RichBlockDetector.parseFenceMetadata`, the fence mode pattern, the artifact-template directive, prompt links, the SVG href
strip. Quadratic, all on the trunk and outside this module, fixed in a separate feed PR: the live-html sanitizer's
`\s+on[a-z]+…` attribute strip (15.0 s at 20,000 spaces) and its lazy `<iframe>`, `<script>`, `<object>`,
`<foreignObject>`, `<base>`, `<link>`, `<embed>` strips, the artifact-template attribute pairs (5.2 s at 20,000 letters), and
the Markdown image paragraph (1.2 s at 10,000 `![`). The feed's own fence detection (`MarkdownBlockParser`,
`RichBlockDetector.parseFenceOpener`, `ThreadRichFenceRoute.endsInsideOpenFence`) is hand-scanned already.

## Parity pass 18 P18G-05..10

Coordinator ruling: follow the contract on the strictness rows and list them in the PR. Foundation's JSONSerialization cannot tell
`1` from `1.0` reliably and keeps the first of two duplicate keys, so `GenUiJSON` replaces it: a reader that follows serde_json
(RFC 8259 grammar, integer literals kept as integers, lone surrogates and control characters refused, numbers out of range refused,
nesting stopped at 128), keeps every object's members in order with keys compared by UTF-16 unit, refuses a duplicated key in a
struct and keeps the last in the root's `initialState` and `intents` maps. It also replaces `exactKeys`: a non-ASCII key still
becomes a placeholder no lookup finds. Each unit is read once and recursion stops at the nesting limit.

| Row | Red result before the fix | Fix |
|---|---|---|
| Lone surrogate test (missing) | passed already: JSONSerialization refuses them too | `testLoneSurrogatesAreInvalidJSON` |
| P18G-05 integer literals | 5 failures in `testIntegerFieldsTakeIntegerLiteralsOnly` | `GenUiValidator.integer` takes an integer NSNumber only |
| P18G-06 null collections | 3 failures in `testNullCollectionsAreRefusedAndNullOptionalsAreAbsent` | refused in `card()` |
| P18G-07 duplicate keys | 5 failures in `testDuplicateKeysFollowTheContract` | `GenUiJSON` |
| P18G-08 string cap | 1 failure in `testTheStringCapCountsScalars` | scalar count |
| nesting and grammar | 2 failures (`testNestingStopsAt128Levels`, `testNumberAndLiteralGrammarIsStrict`) | `GenUiJSON` |
| P18G-09 `type!` after a check | n/a | bound `case let type?` patterns |
| P18G-10 interpolation builds the whole text before the cut | not seen failing: the output is the same, only the allocation changes | `BoundedText` stops at 8,192 units while it builds |

`testTheReaderAgreesWithFoundationWithoutDuplicates` compares the reader with JSONSerialization on both all-features cards and a
mixed document. P18G-02 (the `<details>` fold budget, depth 8) belongs to part 2, where the renderer wiring lives.

Review round 6 (head `7544bfb0061`): serde reads every entry of a map before keeping the last, so an earlier duplicate in
`initialState` or `intents` that is not a state value or an intent refuses the card. `GenUiJSON.parseCard` now returns the
earlier values and the validator checks them (red: 3 failures in `testDuplicateKeysFollowTheContract`). Native applies its full
rules to them, where serde checks only their shape. Two more places where native is stricter than serde, kept: a duplicated
unknown field of a struct, and a number out of range (`1e400`) inside an unknown field, which serde skips without reading.
The 128-level nesting cap also applies inside unknown fields, where serde_json's iterative skip has none: kept on purpose, it

## Contract change at goat2 6c9e189b4f (#6768)

The contract and RN's validator now share conformance vectors (`crates/goat2-contracts/src/genui/text_vectors.json`: 52 text,
12 path, 25 whitespace, SHA-256 `6aacdcd8957cc78a13c9fa1bb8d0e597f82a321e1b453732dc47975252c0ae72`). Native reads a byte-identical
copy at `apps/mobile-ios/Tests/ContractFixtures/genui_text_vectors.json` (the native trunk does not carry the contract file yet),
pinned by the same SHA-256 and counts in `GenUiContractVectorsTests`, which mirrors the five new tests.rs cases. Red: 14 failures.

| Rule | Before | Now |
|---|---|---|
| Boundary before `//` | JavaScript `\s` plus `( " ' =` | Unicode White_Space (`char::is_whitespace`, so U+0085 too), U+FEFF and `( " ' =` |
| Host | ASCII host token only | also refused: the token of ASCII host characters and non-ASCII non-whitespace scalars that has a non-ASCII scalar and a dot (`.`, U+3002, U+FF0E, U+FF61) |
| Path scheme | ASCII `[a-z][a-z0-9+.-]*:` | U+212A counts as `k` in it, so `K:x` with the Kelvin sign is refused |

Neither scan can be super-linear: the tokens after two different `//` cannot overlap, because `/` ends a token.
bounds the reader's recursion. Round 6 P3: `-0` is a float negative zero, as serde_json reads it (red: the sign test). Round 6
P2: the fence scan counter now counts each loop iteration instead of adding the line length afterwards.

## Tests (59)
- `GenUiValidatorTests` (21): every validator case in `genui.test.ts` (6) and every case in `tests.rs` (5), the boolean trap, the
  full path refusal list, the node and depth limits, and the four RN-versus-contract cases above.
- `GenUiRuntimeTests` (9): `genui.test.ts` "evaluates all 5 bindings and resolves all 8 typed intents deterministically", the reducer,
  interpolation and the computed operations, plus the five review cases below.
- `GenUiFenceTests` (9): every GenUI case in `liveVisualBlocks.test.ts` (6), title meta and tilde fences, CRLF fences, and ASCII-only
  fence tags (Turkish dotted and dotless i).
- `GenUiContractGoldenTests` (3) and `GenUiHostileInputTests` (6), described above.

Red first: the test-only commit `fd146b5c5b6` failed to build on the missing `GenUiValidator`. The full case set was written after the
validator, so it was not seen failing against a wrong implementation.

## Review round 1 (head `86ce8697c39`, FAIL: 3 P1, 2 P2)

Red tests in `e0a0e30edbd`, run against `86ce8697c39` sources; fixes in `5fb484c2525` (fence) and `804a9aadef3` (runtime).

| Finding | Red result before the fix | Fix |
|---|---|---|
| P1 `numberText` traps on `1e20` (`Int64` conversion) | `testLargeNumbersFormatLikeJavaScript`: fatal error, Double cannot be converted to Int64 | Number::toString from shortest digits |
| P1 CRLF fence body loses its last character; empty CRLF body traps | `testACRLFFenceKeepsItsWholeBody`: `{"a":1` for `{"a":1}`, then "Can't remove more items" | trim one `\r\n` or `\n` in UTF-16 units (RN `liveVisualBlocks.ts:214`) |
| P1 chained joins grow state exponentially (RN has the same growth) | `testChainedJoinsStayBounded`: 3 steps gave 172,030 units, expected 8,192; it stops at the first failure so the 128-step case cannot hang | bounded join, see Native rules |
| P2 fallback fence language keeps a CRLF (one Character) | `testBuildsAFallbackFenceTheSourceCannotClose`: newline kept in the info string | filter by Unicode scalar (RN `liveVisualBlocks.ts:86`) |
| P2 canonical string equality; radix past UInt64 is NaN | `testStringEqualityComparesCodeUnits` 2 failures; `testRadixNumbersBeyondUInt64ReadLikeJavaScript` 10 failures | UTF-16 equality; exact radix reading rounded to nearest, ties to even |

The radix test also exposed a bug the review did not list: `UInt64(...).map(Double.init)` resolved to `Double(bitPattern:)`, so
`"0xFF"` read as `1.26e-321` where RN reads 255. The new reader replaces that code.

## Review round 2 (head `9d6733ee793`, PASS: no P0 or P1, 2 P2 fixed in this head)

All round-1 findings closed; the reviewer's differential probe against Node (20,000 arbitrary doubles for `numberText`, 420 radix
cases) found only the full-width case below.

| Finding | Red result before the fix | Fix |
|---|---|---|
| P2 `hexDigitValue` reads full-width digits; JavaScript `Number("0x\u{FF26}")` is NaN | 3 failures in `testRadixNumbersBeyondUInt64ReadLikeJavaScript` | ASCII digits only |
| P2 the 8,192-unit cut dropped a whole grapheme (e + combining accent gave 8,191 units; RN's `slice` keeps the e) | 3 failures in `testTheLimitCutsByScalarNotByGrapheme` | one `prefix(_:utf16Units:)` for interpolation and joins, by Unicode scalar; only a surrogate pair across the limit is left out, since a Swift String cannot hold half of one |

NOT RUN: the TS/Rust difference audit beyond the cases above (none found in the ported cases); a property or fuzz pass on the validator.
