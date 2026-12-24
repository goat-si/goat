# Phone Use app names, asserts and longer batches

## Goal
Agents list the apps on a phone, open one by its Korean or English name, learn when an iPhone's Developer Disk Image is missing, check a screen with one call, and finish a batch with one observation. The built-in phone skill teaches all of it.

## Baseline & Audit Evidence
Baseline `goat2` at `3c7479401e`.

- Observed on the pinned sidecar with a simulator: `list_apps` and `resolve_app` exist. `resolve_app` matches only the start of a name and does not find `설정`. `annotate` and `ifChangedSince` are ignored, and no reply carries `ddi_not_mounted`, `dhash64` or `screenHealth`.
- Read in source: a missing developer image and a locked phone both ended as `surface_metadata_invalid`.
- Observed in the host logs of two machines, on iOS simulators and an Android emulator: `taint_clear_requires_clean_observation` after clean observations. Reported for the Android case: a page with a masked password field kept every tap refused as `tainted_session` until the page changed.

## Wiring
| Surface | Core | Host and wire | Agent |
|---|---|---|---|
| Refusals | `surface_leak.rs`, `ios_diagnostics.rs`, `cold_start.rs` | `phone_engine_refusals.rs` | `references/errors.md` |
| App names | `app_catalog.rs`, `sidecar/apps.rs` | `phone_engine_apps.rs` | `phone.listApps`, `phone.openApp` |
| Asserts | `assertion.rs` | `phone_engine_assert.rs` | `phone.assert` |
| Observe | `observe_options.rs` | `phone_engine_handlers.rs` | `annotate`, `ifChangedSince` |
| Batch | none | `phone_engine_batch.rs`, `remote_phone.rs` | `sleep`, `assert`, `finalObserve` |
| Taint | `observe_options.rs`, `state.rs` | `phone_engine_budget.rs` | `sessionTainted`, `taintReason` |

## Decisions
- A missing image or a lock replaces only `surface_metadata_invalid`. A real leak keeps its own code. A cold device gets at most three more reads, and an unattested frame is still never accepted.
- A name opens an app when it is an exact name, else a known alias, else the only installed name that starts that way or differs just in punctuation. "Calculator" never opens "Calculator+" while a better match exists. A partial or misspelled name returns candidates and sends nothing.
- An `unchanged` reply is not an observation. It clears no taint, renews no refs and is accepted only when it proves the screen unlocked, uncurtained and free of password fields.
- `phone.assert` never answers about text on a password screen, and its failure never contains what the screen shows.
- A batch checks every step and resolves every name before step 0. A failed `finalObserve` is reported beside the steps, so input that landed is never hidden.
- `phone_list_apps` and `phone_assert` work at view access from another machine, by the rule that remote use is allowed by default. The list of installed apps becomes readable at that level.
- The sidecar will not clear a taint on a screen with a password field. On exactly that refusal the host reads once more in the background and ends its own taint only if the screen explicitly reports unlocked, not secure, not curtained and attested. If the sidecar holds a taint itself it still refuses input, and observations then say `sessionTainted` with the reason.
- The always-loaded phone text is unchanged. The full skill is a little shorter than before: detail moved to `references/phone.md` so that three built-in skills still fit in one turn.

## Review
- Plan audit (independent, Opus 5.6 high): GO-WITH-FIXES, two P1, all ten findings accepted.
- Final review round 1 (independent, Opus 5.6 high) at `b07ad00418`: GO-WITH-FIXES, no P0, two P1, three P2, all fixed. The four behaviour fixes each have a test that failed first:
  - A denied app that a probe names only among all apps is now remembered when the developer image is missing, so a later Home press stays refused.
  - An app whose name differs in punctuation no longer beats the exact name or an alias.
  - A closing observation is given up shortly before the cell ends, so the steps that ran are still reported.
  - A batch checks a swipe's motion, edge and duration before its first step.
  - The full skill went back under its earlier size.
- Final review round 2 at `3da5c8f306`: GO, no P0 or P1. One of its three P3 items, a sentence in `references/phone.md`, is corrected. Two stay open:
  - On another machine's phone a slow closing observation can still outlast the caller when connecting takes longer than 300 ms. Read in source, not reproduced.
  - No test covers the guard that keeps the host's own refusal from being recorded as a driver taint when another cell clears it at that moment.
- After round 2, not reviewed again: the merges of `goat2`, the rule below, the check of the driver's own `tainted` flag, and the move of batch parsing to `phone_engine_batch_steps.rs`.

## Merge with `skipUnchanged`
`skipUnchanged` (from `goat2`) and `ifChangedSince` both answer `unchanged: true`. The first leaves out only the picture and brings fresh elements, so it counts as an observation. The second brings no elements and keeps the earlier snapshot. `is_unchanged` in `phone_port.rs` is the one place that tells them apart, by the missing elements.

## Verification Proofs
Fresh runs on the branch:
- `cargo test` for `goat2-phone`, `goat2-host-screen`, `goat2-screen-cell`, `goat2-host-skills`, `goat2-contracts` and `goat2-host-mcp-catalog` with a `TMPDIR` that contains no link -> 2691 passed, 0 failed, 1 ignored. With the default macOS `TMPDIR` one upload root test fails, on the baseline too.
- `cargo test -p goat2-host --test remote_phone` -> 8 passed. `cargo check -p goat2-host --all-targets` -> exit 0.
- Clippy for the six crates with warnings denied and `cargo fmt --check` -> exit 0.
- Both taint tests failed before their fix with the reported symptom, and so did the tests for the four behaviour findings of the final review.
- `pnpm check:ratchets` -> one regression, `host-core-src-lines` 88367 of 88000. This branch does not change that crate.
- After merging `goat2` at `c3a265d83a`: the same six crates -> 2771 passed, 0 failed, 1 ignored. `remote_phone` -> 8 passed. Clippy, fmt, discipline, `pnpm check:parity` and `pnpm check:ratchets` -> exit 0.
- After merging `goat2` at `fe94f3d09a`, which tightened the screen API topics: the phone text follows that style, and `phone` is now held to the 7,500 B topic limit like the others. `cargo test -p goat2-host-mcp -p goat2-host-mcp-catalog -p goat2-host-skills` on macOS -> 523 passed, 7 failed. The 7 are `stdio_pool` tests whose fake server uses a `sed` pattern that macOS `sed` does not support. This branch does not change them.
- Observed on a real iOS simulator with the pinned `v0.1.0-alpha.28` driver, through the host engine: `설정` is listed and opens Settings, `ttings` is refused unsent, an assert passes and one fails, and a batch of five steps ends with its closing observation. `annotate` is answered with `annotated: false` and `ifChangedSince` with `unchanged: false`, because this driver ignores both.

NOT RUN: any check of the new code on a physical phone or an Android emulator, and the taint fix on a live page with a password field.
NOT RUN: a real unmounted developer image, and a sidecar that sends `annotate` marks, `unchanged`, `dhash64` or `screenHealth`. Fake sidecars cover these.
NOT RUN: whether the sidecar held its own taint in the reported Android case. If it did, input stays refused there until the sidecar changes, and the observation says why.
