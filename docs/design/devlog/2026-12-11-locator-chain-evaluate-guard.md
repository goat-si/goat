# Locator DOM chain vs the #5249 evaluate guard (Nightly blocker)

## Problem

`ci:full 48748780221` (`Rust tests (host-crates)`) failed on `origin/goat2` `4a069f08b8`:
`screen::tabs::tests::leapfrog::text_label_placeholder_and_test_id_locators_resolve_through_the_read_only_chain`
was refused with `redaction_refused`. Since #5249 (`612f331088`), both evaluate guards refused every
`screen.tab()` locator that uses the read-only DOM chain: text, label, placeholder and testid locators,
the cap-truncated getByRole fallback, and CSS chains with nth or filter. They are the Rust
`cookie_guard` (host relay and `direct_cdp`) and the TS `evaluateGuard` (desktop `AutomationActions`).

## Root cause

`__buildLocatorEvalExpr` in `crates/goat2-screen-cell/src/prelude.js` seeds `let nodes = [document]` and
read `nodes[idx]` (nth) and `nodes[0]` (final element). The guard's alias analysis deliberately treats a
container of `document` as `document` (pinned blocked case `const arr = [document]; arr[0].cookie`), and
the cookie member check fails closed on any bracket other than one constant non-`cookie` string.
Minimal repro, blocked by both guards: `let nodes = [document]; nodes[0];`.

## Decision

Fix the prelude, not the guard: nth uses `nodes.slice(idx, idx + 1)` and the final element is read with
`const [only] = nodes`. No guard rule changed, so Rust and TS stay identical. A more precise guard that
tracked container flow would still accept the script: it never reads `.cookie` or a computed member on
`nodes` or anything taken from it.

## Proof

- RED: the leapfrog locator test on `4a069f08b8`; the new
  `nth_first_last_and_filter_chains_pass_the_evaluate_guard` also fails with the prelude change reverted.
- GREEN: `cargo test --locked -p goat2-host-screen --lib` 548 passed, 0 failed (1 ignored, pre-existing);
  `cargo test --locked -p goat2-screen-cell` 181 passed, 0 failed; `cargo clippy --locked -p goat2-host-screen
  --all-targets -- -D warnings` clean; `cargo fmt --check`; `pnpm check:ratchets`; discipline 0 findings;
  `packages/secret-redaction` `evaluateGuard.test.ts` 2 passed.
- The TS guard accepts the generated script for all 8 step kinds in modes count, text and selector.
- The old and new scripts give identical results in jsdom for 171 chain and mode combinations
  (nth in range, out of range, and as the first step).
- Independent review (Codex `gpt-6.1-terra`, high): P0=0, P1=0.

## Follow-up (pre-existing guard gaps, not changed here)

Container flow that passes both guards today: `const [x] = arr; x.cookie`, `arr.slice(0, 1)[0].cookie`,
`for (const x of arr) x.cookie`, `[document].map((d) => d.cookie)`, `arr.find(Boolean).cookie`, and
`const [w] = [window]` reached through a variable, then `w.localStorage`.

NOT RUN: a real Chromium tab run of the locator chain (covered by jsdom equivalence and the host tests).
