# GitHub issue chat preview (GH-35b)

Stacked on GH-35a `9a86d6184f07f3ad878da3173f0f68ad12dd93e0`; T3 Code `1516df5c74da`; GOAT 1 `origin/dev` `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`. The requested GOAT 1 issue-preview source is absent at that ref; T3's preview and GOAT 2's PR preview provide the comparison.

Issue URLs resolve only against GitHub projects on the same configured authority and environment. The hover card fetches lazily through `issue_get`, drops stale results, shows repository, number, state, title, author and bounded labels, and retains the existing browser link. Existing issue-state strings are used in all nine locales. A screen-level ChatMarkdown regression failed before the preview was wired, then passed; a screenshot was captured in scratch. Unit coverage rejects unconfigured authorities, credentials in URLs, non-HTTPS, PR URLs and wrong environments. The demo fake host serves only configured issue fixtures.

NOT RUN: final combined browser, fakeHost, typecheck, ratchets and v1-lift gates; live GitHub reads; independent review.
