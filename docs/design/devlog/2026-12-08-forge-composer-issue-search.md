# Composer issue search (GH-35e)

Base `88aba0ba8f3c3401ebec193e233877fe37aa375e`; Orca `1ff2ea4ccf43`; T3 Code `1516df5c74da`. Orca debounces the query, searches repository-backed targets, discards stale results, and handles exact numeric references separately. T3's issue tracker provides issue reads and links; it does not supply this composer picker.

Stacked provisionally on local GH-35c `2aab824ced` because the requested remote branch was not yet present. Reuses its repository-scoped `issue_search` and `issue_get` with the existing peer gates; no changes to those methods. The picker searches open and closed issues, resolves exact numbers separately, deduplicates and bounds results, and discards stale replies. An older peer remains PR-only. The existing issue labels and new picker strings cover all nine locales.

The screen regression `ComposerIssues.browser.test.tsx` failed before implementation because `#72` did not display the issue. It passed after implementation, including exact-number insertion. Focused unit tests cover debounce, remote routing, stale replies, reopening, old peer behavior, ranking and issue/PR identity. Disk preflight passed. A Vite demo screenshot shows issue #7688 beside the matching PR. The helper suite passed 193 + 275 after an unrelated GitLab token-rotation case failed once and passed on rerun; workspace and web typecheck, ratchets, v1-lift, focused browser and unit suites passed before the final test assertion.

On code head `52e989ccb9f602ea9a0f40ce46779db011aadad9` the workspace typecheck, ratchets, v1-lift, helper (193 + 275), fakeHost and composer unit tests (46), focused browser (3), contract bless (6), issue fixtures (12), roundtrip (44), fmt, clippy on touched stacked crates, host check, host-forge (416), and forge wiring (71) passed. No dSYM bundles were produced.

NOT RUN: GH-35c remote-head verification and rebase after GH-35c lands; live GitHub search; independent review.

## Published GH-35c stack

Restacked on GH-35c `a11b69f35590ae4452c2315b12f527ae34f0b25e`, based on `8489e15004`. The published helper safely quotes query terms, so the composer now accepts punctuation while still rejecting control characters and oversized input. The punctuation regression failed before that adjustment and passed afterward; no issue-search contract or helper changes were needed.

On code head `dfa417e93a2df1a72c2d1440f5414bad051943d1`, workspace typecheck, ratchets, v1-lift, helper tests (211 + 280), fakeHost and composer unit tests (47), browser tests (17), contract bless (6), issue fixtures (13), roundtrip (44), formatting, clippy, host check, host-forge (420), forge wiring (71), and remote-panel peer tests (11) passed. The first peer test filter selected zero tests; the corrected filter ran all 11. No dSYM bundles were found.

NOT RUN: rebase onto `origin/goat2` after GH-35c lands; live GitHub search; independent review.

## Review fixes

On GH-35c `a11b69f35590ae4452c2315b12f527ae34f0b25e`, four regressions failed before fixes: empty issue queries dispatched reads, a PR-shaped issue response reported transport failure, late issue results changed the highlighted PR, and the listbox announced PR-only search before issue results arrived. The picker now skips empty and single-character nonnumeric queries, debounces and deduplicates in-flight work, and keeps compact, bounded per-session caches. It cancels stale timers and responses, supplies abort signals to ports that support them, and checks cancellation before exact-number reads. The host command transport does not expose an abort operation, so already-sent host reads can finish. PR-shaped issue reads map to `not_found`; numeric search keeps any other matches. Selection tracks item IDs, PR rows remain ahead of later issue rows, and the listbox label follows the advertised capability.

On code head `20b5ae651550ff54e4c6725e34e6cfe38ac7dad7`, workspace typecheck, ratchets, v1-lift, helper tests (211 + 281), fakeHost/composer unit tests (54), browser tests (17), contracts bless/fixtures/roundtrip (6/13/44), formatting, clippy, host check, host-forge (420), forge wiring (71), and peer routing (11) passed. An unrelated GitLab fake-transport test failed in the first helper run and passed on full rerun; a VCS status-stream test timed out in the first host-forge run and passed on full rerun.

NOT RUN: post-landing rebase onto `origin/goat2`; live GitHub search.

## Landed issue-list foundation

Restacked first on GH-35c `da789c1265d617b91463fd4330008fa6a78e90f2`, then onto its landed squash `8b7c015b73eae0a5a2c1724a3613522c00c6fbec`. The composer consumes only number, title, URL, and state from the body-free `IssueListItem`; a regression exercises that actual shape. GH-35c's bounded comment and search paging remains unchanged. The pre-landing wiring run timed out in the unrelated VCS live-status test (70 passed); its full final-base rerun passed.

On code head `98a1e84e72c6583dce006f69c3abe08ffdcccb99` the workspace typecheck, ratchets, v1-lift, helper (212 + 288), fakeHost/composer unit tests (55), browser tests (17), contracts bless/fixtures/roundtrip (6/13/44), formatting, clippy, host check, host-forge (427), forge wiring (71), and peer routing (11) passed. The earlier body-free helper run hit a GitLab fake-CLI failure and passed on full rerun.

NOT RUN: live GitHub search.

## Final integration tip

Rebased onto `3f6baab2cee22286cd91e138c8dd327cf9ac8c38` after four unrelated host, peer, and phone changes landed. On code head `7688866bcafe904553ed9fee4d7a22b0f4690a39`, workspace typecheck, ratchets, v1-lift, helper (212 + 288), fakeHost/composer units (55), browser (17), contracts bless/fixtures/roundtrip (6/13/44), formatting, clippy, host check, host-forge (427), forge wiring (71), and peer routing (11) passed. No dSYM bundles were found. The first helper run hit an unrelated GitLab fake-CLI failure under load; the full rerun passed.

NOT RUN: live GitHub search.

The Windows-only host/peer integration change `62d0c3e69f99e89409301488ccd0596e144cbe2a` landed during verification, so the branch was rebased again. On code head `76a2abcd4f5f664b2816e62409d157541ef39cef`, workspace typecheck, ratchets, v1-lift, formatting, clippy, host check, host-forge (427), wiring (71), and peer routing (11) passed. The earlier helper, browser, unit and contract checks above ran on `7688866bcafe904553ed9fee4d7a22b0f4690a39`; this integration change did not touch their inputs. No dSYM bundles were found.

NOT RUN: live GitHub search.
