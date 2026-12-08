# GitHub rate-limit isolation (RL-A)

Base `5c197f2398d5f10333b11679a883a8aaf55075be`. GOAT 1 `origin/dev` `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`, `packages/source-control-github/src/server/GitHubRequestPolicy.ts:245-305`, records any refusal against one host key. T3 Code `333cad380384dd42cf30c33c5cb95c57c404ca8b`, `packages/source-control-github/src/server/GitHubRequestPolicy.ts:151-166,384-385,423`, uses the same shared backoff. The shipped helper uses its pinned `apps/forge-helper/v1` copy; RL-A adapts that copy and records the adaptation in its manifest.

Fake-transport regressions initially failed because a primary GraphQL refusal paused a core read and a primary search refusal paused GraphQL. A host-boundary regression initially failed because refusal metadata was rejected. Secondary-limit tests cover a body-classified 403 with nonzero quota, a one-minute minimum without Retry-After, safe metadata, and decay after a quiet period. The decay case failed with decay disabled and passed when restored.

Primary refusals are keyed by credential, host and bucket; secondary refusals retain a host-wide pause. REST search paths use the search or code-search bucket. The host mirror persists bucket-specific pauses, while a bounded refusal history supplies `forgeQuota` diagnostics and structured host warnings without credentials or URLs. Legacy aggregate restore remains accepted for older stored pauses. The helper's `check:v1` initially reported two existing manifest drifts in GH-21/GH-22 files; their previously landed adaptations are now documented and hashed.

NOT RUN: full helper suite, workspace typecheck, ratchets, v1-lift, contracts bless/roundtrip, clippy, host check, full host-forge; live GitHub verification.
