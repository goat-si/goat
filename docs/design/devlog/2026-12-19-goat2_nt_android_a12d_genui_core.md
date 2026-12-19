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
- Where RN and Rust differ the Kotlin rejects what either rejects; GenUiValidator.kt lists the 11 differences.
- Proof: the GenUI and splitter tests (40) pass with the Kotlin 2.0.21 compiler and JUnit run directly (~/a12-kotlinc.sh),
  because this Mac is under its disk floor for Gradle. The Gradle gate runs on the lidge relay.
