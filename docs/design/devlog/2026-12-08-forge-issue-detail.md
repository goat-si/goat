# Forge issue detail and repository search

GH-35c builds on GH-35a's admitted issue read. The Pulls screen opens a repository issue search; closing issue links and chat issue previews open a detail view. Search resolves the workspace origin on the host and sends bounded filters through the same credential-scoped forge transport. Issue comments are read in pages of 30, with a bounded older-page control. Independent peer capability bits prevent sending the new methods to older hosts. GitHub search may return incomplete results or stop at 990 rows; the UI reports this. Issue histories above 30,000 comments are explicitly unavailable rather than silently truncated.

Failing first: `ClosingIssues.browser.test.tsx` lacked the issue button and later lacked the latest/older comment pages; `IssuesScreen.browser.test.tsx` lacked the Issues entry; `github-issue.test.ts` lacked both adapter methods; `forge_wiring` rejected `issue_comments` and `issue_search` as `bad_frame`. Subsequent focused browser tests and helper adapter/protocol tests passed. The comment host handler passed before the parent branch moved. A demo screenshot was captured for the list and detail.

Base at first implementation: GH-35a `1c05fff6bb53860d2d38c5347750fe82c6007512`. GH-35a/b subsequently landed as squash `88aba0ba8f3c3401ebec193e233877fe37aa375e`; this branch was rebased onto that integration tip. The chat-preview button failed first because it was absent, then the browser test passed.

NOT RUN: final-tree host, contract, clippy, workspace typecheck, ratchet and v1-lift gates pending.
