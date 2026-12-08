# Composer issue search (GH-35e)

Base `88aba0ba8f3c3401ebec193e233877fe37aa375e`; Orca `1ff2ea4ccf43`; T3 Code `1516df5c74da`. Orca debounces the query, searches repository-backed targets, discards stale results, and handles exact numeric references separately. T3's issue tracker provides issue reads and links; it does not supply this composer picker.

GH-35c currently implements `issue_search` with repository-scoped GitHub search, validated qualifiers, a capability and a peer gate. It is not yet on `origin/goat2`. Reusing it avoids a competing wire method. The composer will need separate open/closed searches and an exact `issue_get` for numeric queries; results must be bounded and stale responses discarded.

The new screen regression `ComposerIssues.browser.test.tsx` fails before implementation: `#72` does not display the issue. Disk preflight passed.

NOT RUN: implementation, helper and host tests, typecheck, ratchets, v1-lift, contract and Rust gates, green browser test, screenshot.
