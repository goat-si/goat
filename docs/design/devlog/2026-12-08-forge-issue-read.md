# GitHub issue read foundation (GH-35a)

Base `71ff7ddfb228644795684d1cfe9aed82e4c6ac11`; T3 Code `1516df5c74da`; Orca `1ff2ea4ccf43`; GOAT 1 `origin/dev` `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`.

A new `issue.get` helper operation reads the GitHub issue REST endpoint through the pinned credential and existing quota/backoff policy, refusing redirects. It admits only the requested HTTPS host/repository/issue URL, excludes GitHub pull request responses, and bounds title, body, labels, assignees and response bytes. The host repeats the identity, URL and bounds validation. The `issue_get` wire frame is separately advertised and remote peers must announce `ui_remote_panels.issue_get/1` before it is sent. The web port checks the host's method capability. The read has no persisted cache and remains scoped to the admitted account and destination.

The fake transport regression initially failed because the adapter had no issue read. Passing cases cover a closed issue, invalid URL and identity, PR masquerades, oversized body, malformed label, 401/404/redirect and credential isolation. Wire fixtures, host handler and peer routing coverage are included.

T3's tracker uses GraphQL and paginates labels, assignees and linked closing PRs; this slice returns the bounded issue fields only, without issue history or linked PRs. Orca also reads comments and timeline, which remain later slices. The specified GOAT 1 issue-preview file does not exist on the pinned `origin/dev` and its `ChatMarkdown.tsx` is 1,631 lines; that comparison is unavailable at this ref.

NOT RUN: final full helper and Rust gates, peer tests, live GitHub reads, independent review.
