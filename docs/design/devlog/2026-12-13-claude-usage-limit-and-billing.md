# Claude usage-limit retry and billing failures

## Goal and baseline

#5692 and #5693 cover Claude recovery from 429 and HTTP 400 billing failures. The
reports used nightly `41e5670357fa`. The Linux fix branch started at
`8829770dfd43` and the first implementation commit is `0173eabfd3`.

## Audit and decisions

- Observed in the host retry path that an open run-scoped usage-limit request
  with an active actor fell through to failed workspace preparation. Refuse the
  command while the run is active, guard the button in the composer, and keep
  the expected run ID when replaying the failed inputs.
- Observed with the Claude CLI and a loopback HTTP 400 fixture that the
  synthetic assistant frame carries `billing_error` before the terminal
  `api_error` result. Recognize that signal and the structured retry forms,
  and emit fixed billing guidance. No incoming error text is copied into the
  billing guidance.

## Verification

- On the baseline web code, the new composer test failed because the Retry
  button was enabled. With the change, the focused test file passed all 5 tests.
- Chromium on Linux with an isolated fake host showed Retry disabled while the
  429 run was active and enabled after that same run failed. One click then
  sent exactly one retry command with the original run ID.
- The PR records the remaining Linux check results.
- NOT RUN: macOS desktop and a live Anthropic billing account. The Linux
  checks use loopback, fake-engine, and fake-host fixtures.
