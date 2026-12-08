# Required-check heading fix

On base `806ad51729890fc06ac995bc80a7d93649b2894c`, the PR detail checks heading now uses the same unknown/incomplete required-policy condition as the explanatory note. A passing reported check no longer presents the aggregate as passing while the required policy is unknown.

Failing first: the focused browser cases for `unknown` and `incomplete` each failed before the change because the neutral heading was absent. After the change, all 71 PR actions browser tests passed. Workspace typecheck, ratchets, v1-lift, `git diff --check`, and all 29 fakeHost unit tests passed. Playwright captured the demo PR checks section with an unknown policy and passing reported checks.
