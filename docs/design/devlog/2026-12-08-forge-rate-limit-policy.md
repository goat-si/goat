# GitHub rate-limit isolation (RL-A)

Base `5c197f2398d5f10333b11679a883a8aaf55075be`. GOAT 1 `origin/dev` `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`, `packages/source-control-github/src/server/GitHubRequestPolicy.ts:245-305`, records any refusal against one host key. T3 Code `333cad380384dd42cf30c33c5cb95c57c404ca8b`, `packages/source-control-github/src/server/GitHubRequestPolicy.ts:151-166,384-385,423`, uses the same shared backoff. The shipped helper uses its pinned `apps/forge-helper/v1` copy; RL-A adapts that copy and records the adaptation in its manifest.

Fake-transport regressions initially failed because a primary GraphQL refusal paused a core read and a primary search refusal paused GraphQL. A host-boundary regression initially failed because refusal metadata was rejected. Secondary-limit tests cover a body-classified 403 with nonzero quota, a one-minute minimum without Retry-After, safe metadata, and decay after a quiet period. The decay case failed with decay disabled and passed when restored.

Primary refusals are keyed by credential, host and bucket; secondary refusals retain a host-wide pause. REST search paths use the search or code-search bucket. The host mirror persists bucket-specific pauses, while a bounded refusal history supplies `forgeQuota` diagnostics and structured host warnings without credentials or URLs. Legacy aggregate restore remains accepted for older stored pauses. If a request is canceled after GitHub refuses it, the helper forwards its bounded refusal and pause metadata in the cancellation reply; the host records the late refusal and only merges a pause when the refusal sequence is new, preventing stale canceled replies from restoring a cleared pause. GitHub-specific attempts decay after quiet periods without changing other providers. The helper's `check:v1` initially reported two existing manifest drifts in GH-21/GH-22 files; their previously landed adaptations are now documented and hashed.

NOT RUN: full helper suite, workspace typecheck, ratchets, v1-lift, contracts bless/roundtrip, clippy, host check, full host-forge; live GitHub verification.

## Verification

Rebased onto `1394bb6c3ea343deda51d0d9d6b88e88f911263d`, including the landed host-forge module split. On code head `1b34ace086fdc14b771f82225d7c4a9718d4013f`, the helper suite (226 + 302), workspace typecheck, ratchets, v1-lift, `check:v1`, formatting, contracts bless (6) and roundtrip (45), clippy on the touched host crates, host check, host-forge (437), and the host-diagnostics handler test passed. The late-response tests cover cancellation, retention of new refusal and pause records, rejection of stale pause resurrection, and a credential canary in pause metadata. A helper process test timed out under high load in an earlier run and passed on a full rerun. An incremental cargo test was started while the load was above the lane threshold and stopped; it was rerun successfully after load dropped.

NOT RUN: live GitHub rate-limit verification; cross-platform host verification.

## Review fixes in progress

The route-mismatch fake transport, GraphQL primary-without-headers fake transport, host reversed-snapshot/restart case, and same-credential snapshot capture race all failed before their fixes. Mismatched primary refusals now fence both the reported resource and the request's route; both pauses survive helper restart. GraphQL `RATE_LIMITED` and explicit primary wording count as primary; explicit secondary wording takes precedence, and otherwise ambiguous refusals default to secondary.

The helper serializes quota/pause snapshot capture for the same credential and attaches a monotonic helper-generation revision. The host validates revisions and only applies a newer snapshot, for normal and canceled replies. Refusal events retain their independent sequence and logging. Snapshot revision eviction keeps credentials with outstanding replies so a stale in-flight response cannot become current after cache churn.

NOT RUN: final rebased gates and live GitHub rate-limit verification.

The review fixes were rebased onto `1a41a9ad2db3b3730746d23fc99b3521804ed7ff`. On code head `7298992dcaf609c0e04f30ae9fd2887fa6236faa`, the helper suite (228 + 305), workspace typecheck, ratchets, v1-lift, `check:v1`, formatting, contracts bless (6) and roundtrip (45), clippy on touched host crates, host check, host-forge (438), and the host-diagnostics handler test passed. The snapshot regression verifies reversed normal and canceled responses, quota and pause preservation, and restart restoration; the fake-transport mismatch regression verifies both routing buckets after restart. An initial clippy run identified style warnings, which were fixed before the passing run.

NOT RUN: live GitHub rate-limit verification; cross-platform host verification.
