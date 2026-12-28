# Three test failures before the freeze, two of them with a product bug behind them

## Goal

Clear two failures of CI `lane=rust` run 52130350581 and one failure of the release script tests. Found and measured on `d0a2e3c6f5`, then rebased on `96b908b6a4`.

## Causes

| Test | Cause | Fault of |
|---|---|---|
| `goat2-engine-acp` `omp_thinking_ignores_other_options_and_non_omp_agents` | #7581 passes picked options on to registry agents, as v1 did (adapter.ts:6076-6113). The test still expected an empty plan | the test, and **the product** (below) |
| `goat2-engine-sdk` `an_engine_that_does_not_answer_is_needed_for_two_reads` | A stopped engine could still count as needed (below) | **the product** |
| `server-archive-layout.test.ts`, the archive script test | #7581 made the script require `aside-acp`. The fake `cargo` did not create it | the test |

### A picked mode could replace the runtime mode

The planned option writes are optional: the engine skips one when the live session lacks the option or does not list the value. An
agent that offers no `thinking` or `permission_mode` therefore receives neither, although the plan names them.

The mode option was left out only while planning, from the options known then. The runtime mode is written first, then the model, then
the other options. When an agent offered its mode option only after the model changed, a saved `permission_mode` was written over the
runtime mode. Observed with the fake agent: a session in approval-required mode was set to `yolo`.

### A stopped engine still counted as needed

An ordinary stop marks the session as ended at once. The flag for known background work changes only when the reader of the engine's
output sees the end, which can be after the stop returned. In between, `background_work_now` and `has_pending_background_work` answered
true for an engine that had known work.

## Decisions

- The engine checks an optional write against the live options again right before it sends it, and skips the session's mode option.
- The old plan-level test is replaced by tests of what the agent receives, for OMP and for another agent, with the options offered and not.
- Both answers about background work are false from the start of a stop. Waiting in the test would have hidden the wrong answer.
- The fake `cargo` creates each binary only when its package is asked for. The test also covers the script's refusal without `aside-acp`.

## Verification Proofs

Linux x64, 4 cores.

- Before the fixes: `a_mode_option_that_appears_with_the_model_stays_with_the_runtime_mode`,
  `a_stopped_engine_is_not_needed_before_its_end_is_read` and the archive script test failed, each for the cause above. After: they pass.
- `cargo test` for all of `goat2-engine-acp` and `goat2-engine-sdk`: no failure.
- `omo_background_waits` with the fix, `RUST_TEST_THREADS=4` beside 8 busy loops: 50 of 50 runs passed. The failing test alone, on one core
  shared with 6 busy loops: 25 of 25 passed.

## Open Gaps

- The CI failure of `omo_background_waits` did not occur here without the fix either (20 runs under load, 25 on one shared core). The
  proof of the cause is the unit test, which holds the session in the state between the stop and the end of the output.
- NOT RUN: macOS and Windows, a real OMP or OmO engine, CI.
