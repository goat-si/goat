# GitHub issue read foundation (GH-35a)

Initial base `71ff7ddfb228644795684d1cfe9aed82e4c6ac11`; rebased on `1e70465cf24d2f499162140ebd015399427b61dc` after GH-27 and remote settings landed. T3 Code `1516df5c74da`; Orca `1ff2ea4ccf43`; GOAT 1 `origin/dev` `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`.

A new `issue.get` helper operation reads the GitHub issue REST endpoint through the pinned credential and existing quota/backoff policy, refusing redirects. It admits only the requested HTTPS host/repository/issue URL, excludes GitHub pull request responses, and bounds title, body, labels, assignees and response bytes. The host repeats the identity, URL and bounds validation. The `issue_get` wire frame is separately advertised and remote peers must announce `ui_remote_panels.issue_get/1` before it is sent. The web port checks the host's method capability. The read has no persisted cache and remains scoped to the admitted account and destination.

The fake transport regression initially failed because the adapter had no issue read. Passing cases cover a closed issue, invalid URL and identity, PR masquerades, oversized body, malformed label, 401/404/redirect and credential isolation. Wire fixtures, host handler and peer routing coverage are included.

T3's tracker uses GraphQL and paginates labels, assignees and linked closing PRs; this slice returns the bounded issue fields only, without issue history or linked PRs. Orca also reads comments and timeline, which remain later slices. The specified GOAT 1 issue-preview file does not exist on the pinned `origin/dev` and its `ChatMarkdown.tsx` is 1,631 lines; that comparison is unavailable at this ref.

On code head `cfbebeaeb5b801664be6728d035d424ed52d0a5d`, the full helper suite passed 190 + 261 tests, workspace typecheck, ratchets, v1-lift and fakeHost/ForgePort unit tests (52) passed, and contract bless (6), issue fixtures (12) and roundtrip (44) passed. Host check, clippy on touched crates, forge host tests (411), peer guard test and focused browser tests (94) passed. The final forge wiring suite passed 70 tests, including the issue read and capability checks. An earlier wiring run passed the issue handler but timed out in the VCS live-status test; that case passed alone and the full suite passed on rerun. Formatting passed and no `.dSYM` bundles were found.

NOT RUN: live GitHub reads; independent review; GOAT 1 issue-preview comparison (the requested file is absent at the pinned ref).

## Latest-base rebase

Rebased on `5e589ef96d876301b769f0ea354695f298a0919f`; the combined stack at preview code head `7a0af7ada0cab3dedfc6e47f9180041aca685014` passed contract bless (6), issue fixtures (12), roundtrip (44), workspace typecheck, ratchets, v1-lift, helper tests (191 + 264), fakeHost/port/preview unit tests (55), focused browser tests (24), formatting, host check, clippy on touched crates and host-forge (412). The wiring suite passed 69 and timed out in the existing VCS live-status stream test; the issue handler passed. The independent GH-35a review raised the existing cross-repository forge access model; the lead accepted that model for this slice because existing PR reads and previews use it too.

The wiring suite reran on code head `8f9bc0cbd5b6a7530cd471ce255629f4e094a147`, based on `c7fd8d8532c6ecf8b6c0cea83290a0e08814deb2`, and passed all 70 tests.

NOT RUN: live GitHub reads; GOAT 1 issue-preview comparison (the requested file is absent at the pinned ref).
