# GitHub issue chat preview (GH-35b)

Stacked on GH-35a `a5f7d6527f8beb8af2be2de35e346c2a5d812c11`, based on `a69162f1b132bc27e8381a731536542dd278669d`; T3 Code `1516df5c74da`; GOAT 1 `origin/dev` `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`. The requested GOAT 1 issue-preview source is absent at that ref; T3's preview and GOAT 2's PR preview provide the comparison.

Issue URLs resolve only against GitHub projects on the same configured authority and environment. The hover card fetches lazily through `issue_get`, drops stale results, shows repository, number, state, title, author and bounded labels, and retains the existing browser link. Existing issue-state strings are used in all nine locales. A screen-level ChatMarkdown regression failed before the preview was wired, then passed; a screenshot was captured in scratch. Unit coverage rejects unconfigured authorities, credentials in URLs, non-HTTPS, PR URLs and wrong environments. The demo fake host serves only configured issue fixtures.

NOT RUN: final combined browser, fakeHost, typecheck, ratchets and v1-lift gates; live GitHub reads; independent review.
