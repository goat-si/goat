# Composer issue search (GH-35e)

Base `88aba0ba8f3c3401ebec193e233877fe37aa375e`; Orca `1ff2ea4ccf43`; T3 Code `1516df5c74da`. Orca debounces the query, searches repository-backed targets, discards stale results, and handles exact numeric references separately. T3's issue tracker provides issue reads and links; it does not supply this composer picker.

Stacked provisionally on local GH-35c `2aab824ced` because the requested remote branch was not yet present. Reuses its repository-scoped `issue_search` and `issue_get` with the existing peer gates; no changes to those methods. The picker searches open and closed issues, resolves exact numbers separately, deduplicates and bounds results, and discards stale replies. An older peer remains PR-only. The existing issue labels and new picker strings cover all nine locales.

The screen regression `ComposerIssues.browser.test.tsx` failed before implementation because `#72` did not display the issue. It passed after implementation, including exact-number insertion. Focused unit tests cover debounce, remote routing, stale replies, reopening, old peer behavior, ranking and issue/PR identity. Disk preflight passed. A Vite demo screenshot shows issue #7688 beside the matching PR. The helper suite passed 193 + 275 after an unrelated GitLab token-rotation case failed once and passed on rerun; workspace and web typecheck, ratchets, v1-lift, focused browser and unit suites passed before the final test assertion.

On code head `52e989ccb9f602ea9a0f40ce46779db011aadad9` the workspace typecheck, ratchets, v1-lift, helper (193 + 275), fakeHost and composer unit tests (46), focused browser (3), contract bless (6), issue fixtures (12), roundtrip (44), fmt, clippy on touched stacked crates, host check, host-forge (416), and forge wiring (71) passed. No dSYM bundles were produced.

NOT RUN: GH-35c remote-head verification and rebase after GH-35c lands; live GitHub search; independent review.
