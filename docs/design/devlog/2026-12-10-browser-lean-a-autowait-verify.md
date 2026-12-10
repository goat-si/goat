# Browser Lean A: in-page waitFor, single-hop action verification, one-call screenshot

## Goal
tab.waitFor resolves generic elements (div, span, [data-testid]) and split inline text in milliseconds instead of
timing out; ordinary click, type, press, navigate and openTab come back verdict "confirmed" in one hop on both the
Desktop browser and the headless helper (and stay "unverifiable" when nothing observable changed); a no-arg
tab.screenshot() stops paying for a full observe.

## Baseline & Audit Evidence
Baseline origin/goat2 a063a02e24 (2026-12-10). Inferred from reading code at that commit:
- apps/desktop/src/screen/ScreenTabVerify.ts checkCondition matched a selector only through obs.elements, which
  omit generic containers, and text only on one element's text/name; each 100 ms poll ran a full observe()
  (DOMSnapshot + AX tree) and Manager.ts disabled the Accessibility domain after every observe.
- apps/browser-helper/src/conditions.ts parseCondition refused load/domContentLoaded/networkIdle.
- apps/desktop/src/preview/automation/AutomationActions.ts actionProbe ignored readActiveElement, and
  apps/desktop/src/screen/ScreenTabOps.ts left verifyTarget undefined for CSS/role selectors and targetless input.
- apps/browser-helper never attached _verification, so every headless action was "unverifiable".
- crates/goat2-screen-cell/src/prelude.js no-arg tab.screenshot() ran observe({ screenshot: true }) and dropped
  the observation.

## Decisions
- One shared isolated-world script pair in packages/secret-redaction/src/pageWitness.ts (both apps already depend
  on that package): an in-page wait (MutationObserver + animation frame + 100 ms safety poll, first check at once)
  and an action witness (structural mutation counter, input/change/toggle events on the focused element, focused
  field hashes that skip sensitive fields). Lane, 2026-12-10.
- Mutation evidence counts only after the page was quiet for 200 ms before the action; reads (observe, waits)
  install the witness early. type_text confirms only on its field's own value. Lane, 2026-12-10.
- Text waits never answer from masked or credential-labelled regions; a needle that overlaps a value the masking
  knows, a fence, or unreadable secrets fall back to the masked observe() path. Wait selectors with partial
  attribute matches or any value-attribute match are refused. Review rounds 1-2 (codex gpt-6.1-terra xhigh).
- Role selectors, element refs, points and value conditions keep the observe() poll.
- No contract change: wait_for results gain optional elapsedMs, reason and selectorMatched in the JSON value the
  host already passes through.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_browser-lean-a-autowait-verify | Browser-Lean-A | this entry | see the PR head (2026-12-10) |

## Verification Proofs
Observed on the branch tip, 2026-12-10, on a build Mac with Google Chrome installed:
- RED first: apps/browser-helper/test/autoWaitVerify.test.ts and apps/desktop/src/screen/ScreenTabChromium.test.ts
  (real headless Chrome) failed on the original sources (2 s timeouts on a generic div, networkIdle refused, no
  verdicts) and pass now; the screenshot and timeout-alias host test
  crates/goat2-host-screen/src/screen/tabs/lean_wait_tests.rs failed before the prelude change.
- pnpm --filter @goat2/browser-helper test -> 170 passed. Desktop node --test "src/**/*.test.ts" -> 1436 passed,
  0 failed, 6 skipped. packages/secret-redaction -> 509 passed.
- cargo fmt --all -- --check -> clean. cargo clippy --locked -p goat2-contracts -p goat2-screen-cell
  -p goat2-host-screen --all-targets -- -D warnings -> clean. cargo test --locked (same crates) -> 0 failed.
- pnpm -r typecheck -> exit 0. pnpm check:ratchets -> exit 0 (Cut-0 ceilings unchanged).
  node scripts/check-discipline.ts origin/goat2 HEAD -> 0 findings.
NOT RUN: full CI lane (scripts/ci-full.sh), Windows and Linux runs of the Chrome-backed tests, a live packaged
Desktop app session.

## Open Gaps
- P2 (review): text in open shadow roots or frames is checked by one observe() at the end of the wait, so such text
  waits take the whole timeout. Next: walk open shadow roots in the in-page text check.
- P2 (review): networkIdle maps to the loaded nav phase, as the Desktop browser already did; a real network-idle
  signal is a follow-up for both backends.
- P2: non-wait ops (click, hover, ...) still accept arbitrary selectors as before this slice.
