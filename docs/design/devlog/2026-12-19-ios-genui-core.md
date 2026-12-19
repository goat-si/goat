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

## Tests (25)
- `GenUiValidatorTests` (14): every validator case in `genui.test.ts` (6) and every case in `tests.rs` (5, without the serde round
  trip), plus the boolean trap, the full path refusal list, and the node and depth limits.
- `GenUiRuntimeTests` (4): `genui.test.ts` "evaluates all 5 bindings and resolves all 8 typed intents deterministically", the reducer,
  interpolation and the computed operations.
- `GenUiFenceTests` (7): every GenUI case in `liveVisualBlocks.test.ts` (6) plus title meta and tilde fences.

Red first: the test-only commit `fd146b5c5b6` failed to build on the missing `GenUiValidator`. The full case set was written after the
validator, so it was not seen failing against a wrong implementation.

NOT RUN: the TS/Rust difference audit beyond the cases above (none found in the ported cases); a property or fuzz pass on the validator.
