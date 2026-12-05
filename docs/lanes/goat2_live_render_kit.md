# Offline Live Render

Starting checkout: 91612e6346170d8d1dd1d94ff215e74bd830262f. Streaming tab follow and opt-in CDN support belong to the sibling swarm. Each slice checks the remote siblings before editing and stacks on overlapping work.

| Slice | Implementation and acceptance | Integration |
| --- | --- | --- |
| S1 | Shared and web-copy fragment bootstrap, including mobile consumption. Token-based CSS, tab navigation and focus/touch tooltips. Exercise each control in a rendered frame and inspect light and dark screenshots at 320, 736 and 1024 CSS pixels. | Light independent review, green TS gates, squash. |
| S2 | Extend the offline chart runtime and lazy entry points. Exercise ten families, labeled units, screen-reader summaries, theme redraw, finite transitions, reduced motion and bundled currentColor icons. Preserve existing chart APIs and runtime budget. | Light independent review, green TS gates, squash. |
| S3 | Trace GOAT 1 actions and implement one localized overflow menu per frame on web and mobile. Verify copy, file, source, expanded presentation and recovery through the real frame entry points as supported on each platform. | Light independent review, nine locales, green TS gates, squash. |
| S4 | Mirror the delivered kit in the host bootstrap and document class families in both instruction variants. Verify host parity, strict default CSP and existing fragment checks. | Full independent review. Rebase after sibling host landing, then send READY to Desk A. |

Each TS candidate requires the touched suites, workspace typecheck, ratchets and i18n. Record exact heads, screenshots and landed squash SHAs here as they become available.
