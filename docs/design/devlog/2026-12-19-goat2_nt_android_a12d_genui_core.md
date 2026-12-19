# 2026-12-19 · goat2_nt_android_a12d_genui_core

Lane A12, GenUI part 1 of 2. Base `origin/goat2_native_android_trunk` at `18763bf0ab`.

## Scope

Parity pass 14 rows R14-A02 (validator) and R14-A03 (runtime), plus the pure parts of R14-A01 (genui and
interactive-card fence recognition) and R14-A08 (the per-message budget). No UI: the cards, strings, scope callbacks and
the budget across details folds are part 2.

## Plan

| Part | Files | RN and Rust truth |
|---|---|---|
| Models, 22 nodes, 5 bindings, 8 intents | genui/GenUiModels.kt | contracts-rs generated GenUi*.ts, goat2-contracts genui/mod.rs |
| Strict JSON reader | genui/GenUiJsonReader.kt | validate.ts:650-667 (JSON.parse), serde_json |
| Validator and path check | genui/GenUiValidator.kt, GenUiNodeValidator.kt | validate.ts:28-736, validate.rs |
| Runtime | genui/GenUiRuntime.kt | runtime.ts:10-285 |
| Fence split and budget | livehtml/LiveVisualBlocks.kt | liveVisualBlocks.ts:41-277 |

## Results

- Written by a Gemini Neon worker with tests first; the tests fail to compile on the base. Conformance tests port every
  case of RN genui.test.ts and the Rust tests.rs, plus path, egress, key, size, depth and collection edge cases.
- Review by Codex gpt-6.1-terra (high), none of whose code is here, as two reviewers: validator rules (3 rounds) and
  JSON reader, runtime and splitter (3 rounds). Both PASS at 99436a4451. Findings fixed, each red then fix:
  - explicit null for initialState, bindings and intents is rejected (Rust rejects it; RN accepts it) (1be42f7442, 5f722a87d0);
  - the //host check treats ECMAScript whitespace (U+FEFF and others) as a boundary, as RN's \s does (same commits);
  - a computed join is capped at 4,096 chars and template interpolation is built within its 8,192 cap; RN has neither
    cap on join, so chained joins could grow without bound (bb5a161218, e38aa3e122);
  - byte caps are counted without encoding the whole input (64346fc3d8, 99436a4451).
  One finding withdrawn in round 3: the splitter copies a huge fence body linearly before rejecting it, like the rest
  of the renderer path and RN.
- First version: where RN and Rust differed, the Kotlin rejected what either rejected. Parity pass 15 (rows N16-201 to
  N16-206) and the coordinator's ruling replaced that: the Rust contract is the reference, so where RN differs the
  Kotlin follows the contract (red 7db6fb5e26, fix 4b37f66964). GenUiValidator.kt lists each difference. In short:
  - N16-201 (P0): ASCII-only case folding and Rust's exact //host scan. Unicode lowercasing turned "//localhost" plus
    U+0130 or U+212A into another host and let it through. Text with U+00A0 or U+FEFF before "//host" is now accepted
    as the contract accepts it (RN rejects it).
  - N16-202: fence tags lowercased with Locale.ROOT (Turkish locale), JS whitespace around the fence tag (RN code).
  - N16-203: explicit null initialState, bindings or intents stays rejected: non-Option fields with serde(default).
  - N16-204: the reader behaves like serde_json: unknown fields are ignored whatever they hold; a duplicated field that
    is read fails, duplicate map keys keep the last value; lone surrogates and out-of-range numbers fail only where
    read; depth 128; no leading BOM.
  - N16-205: 1.0 and 2e0 stay rejected for integer fields, as in Rust.
  - N16-206: path rules exactly as validate_genui_relative_path ("src:main.rs" accepted, RN rejects it); string
    length in Unicode scalar values; Rust's error code for submit_form.fields over 128.
  - The contract's four golden fixtures and its roundtrip are ported (a test-only writer re-encodes the parsed model);
    JSON Schema conformance is not portable.
  - N16-207 (P2, runtime edge cases) follows in a later PR.
- Proof: the GenUI and splitter tests (48) pass with the Kotlin 2.0.21 compiler and JUnit run directly (~/a12-kotlinc.sh),
  because this Mac is under its disk floor for Gradle. The Gradle gate runs on the lidge relay.
- Contract update goat2 #6768 (6c9e189b4f), which aligned the TypeScript and Rust validators with shared vectors
  (crates/goat2-contracts/src/genui/text_vectors.json). The contract moved, so part 1 follows it again
  (red f3c86328db, fix 7fbdb87192):
  - the //host boundary is now any of the 25 Unicode White_Space scalars, U+FEFF, or ( " ' =, so U+00A0 or U+FEFF
    before "//host" is rejected again (replacing the N16-201 note above);
  - a host token with a non-ASCII scalar and a dot (., U+3002, U+FF0E, U+FF61) is rejected, with no IDNA mapping;
  - a relativePath that starts with a URI scheme is rejected, U+212A counted as k, so "src:main.rs" and "mailto:x" are
    rejected (replacing the N16-206 note above).
  GenUiContractTextVectorsTest reads a copy of the vectors and pins SHA-256 6aacdcd8...0ae72 and the counts (52 text,
  12 path, 25 whitespace), so a later contract change fails here. On the red commit 5 of 44 GenUI tests fail; after
  the fix the GenUI and splitter tests (60) pass with ~/a12-kotlinc.sh.
