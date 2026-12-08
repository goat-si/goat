# Forge GH-31: grouped watch fingerprints

Base `71ff7ddfb228644795684d1cfe9aed82e4c6ac11`. GH-29 touches the same watch code; integrate its landed revision before final delivery.

The helper sends up to ten GitHub PR aliases through the pinned GraphQL credential and quota middleware. Alias identities and fields are validated; missing, null or invalid results fall back to full per-PR reads. The host groups only identical host and credential identities, rechecks snapshots before and after dispatch, and stores only a credential-scoped opaque digest. Existing ETag-backed full reads are unchanged.

Watches skip unchanged fingerprints for at most four polls; the fifth performs the existing full read. Pending wakes, failed reads, unknown check state and the no-check deadline force a full read. An unavailable or invalid batch falls back individually. Fingerprints advance only after the full detail and activity read succeeds, and persisted fields default for older watches.

Failing first: the helper fake transport tests failed before the batch module existed; the host planning tests failed to compile before their planner existed. After implementation, the host scoped-backend test passed unchanged, changed, periodic, per-alias and batch-failure read counts. The host-forge grouping test passed same-host mixed-account and mixed-credential isolation, batch bounds, null fallback and rotation checks. The helper suite passed 428 tests before the final small identity-validation test addition; focused helper tests also passed. Host `pr_watch` passed 26 tests; host/core test compilation, two-crate Clippy and four-thread forge wiring (70 tests) passed on the initial base. Workspace typecheck, ratchets and formatting passed.

NOT RUN: final integration with GH-29, current-base revalidation and branch push. No contract root or UI changed.

Rebased onto GH-29 squash `26654285833b77a1ef9c7094b3bed32c1590e765`, keeping its retained-context, typed wake counters, capability guards and regression tests. The GitHub request validates repository and PR number returned by every alias, and PR numbers above GraphQL's signed integer range individually fall back to full reads.

NOT RUN: post-rebase final gates and push.

## Handoff to PRW-QUOTA

Stopped on coordinator request because PRW-QUOTA is implementing the same slice. The post-rebase host test compilation passed; the following watch test run was interrupted during compilation. Earlier on the GH-29 base, 37 watch tests, 70 forge wiring tests, 447 helper tests, host/core check, two-crate Clippy, typecheck and ratchets passed. These are not evidence for the final WIP tree.

NOT RUN: Final watch tests and remaining gates on the WIP tree; tests may be red. No PR opened.

Continued by PRW-QUOTA in [2026-12-08-pr-watch-quota.md](./2026-12-08-pr-watch-quota.md): the fingerprint now carries separate status and remarks digests, and the host plans reads per pull request as GOAT 1 / v1 does, replacing the skip-four-polls planner above.
