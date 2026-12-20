# N19-301 · Android demo thread badges

The original investigation and changes remain on `goat2_nt_android_a7_demo_badges` at `218b2220e7`.
This fixture-only follow-up starts at stage_13 `c2a7bce15f31`. The keeper found that the streaming
thread's #6423 badge and the relay thread's #6396 badge had no matching links. The original
regression failed on #6423. The archived and second-page rows also had unmatched badges.

| Step | Result |
| --- | --- |
| Recover the four PR fixtures from `aabfe48051` | `e8dd0a7c59` uses the URLs from both Preview thread pages for initial links and machine selection. |
| Preserve existing demo review links | The streaming thread keeps watched #6537 and merged #6520 alongside open #6423. |
| Check the real Preview client | `DemoThreadBadgeLinksTest` loads both pages and checks #6423 open, #6396 and #6350 merged, and #6312 closed, including URL, number, snapshot and detail on each thread's machine. |

In `apps/mobile-android`, the locked offline `:app:testPreviewDebugUnitTest` run with
`-Pandroid.builder.sdkDownload=false` exited 0. The four filters were `DemoThreadBadgeLinksTest`,
`ThreadPullRequestsMachineTest`, `ThreadPullRequestsStateHolderTest` and `PullRequestListStateHolderTest`.
JUnit reported 15 passed, zero failures, errors or skips. The open PR list now includes #6423.

NOT RUN: Full gate, contact sheets and device checks are deferred to combined QA.
On a fresh demo, open each badged thread, including archived and older threads. Compare its
badge with Linked pull requests, open the matching detail and check the same PR in Git overview.
