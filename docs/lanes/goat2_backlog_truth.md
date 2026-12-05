# P0 and P1 backlog audit

On 2026-12-05 eight read-only section reviews checked the headings and performance tables against `origin/goat2` at `c6f00ff5c292`. Two follow-up reviews traced overlapping PR flows and performance/operations claims. Reviewers used the first-parent landing history, lane records and the code or tests present at the audit revision. The [phone audit](goat2_p1_phone_ui.md) and [six-row UI audit](goat2_p1_ui_batch2.md) supplied historical test results for 13 rows.

The pre-landing refresh through `be0cc8fc17a3` added cc-04’s fenced-list follow-up. The [desktop lane record](goat2_p1_web_thread_ui.md) gives its findings for all eight assigned desktop rows. They retain the requested branch ownership labels.

Each heading or numbered performance row counts once. DONE means the reported defect or explicitly scoped work landed. PARTIAL identifies a missing acceptance item. OPEN cites the remaining implementation gap. DEFERRED/DECIDED records a documented disposition. OWNER identifies a decision or operational evidence that needs the owner. IN PROGRESS identifies the branch explicitly assigned the row, even when an earlier implementation already landed. Earlier reports inside disclosure blocks describe their original revisions.

| Backlog | DONE | PARTIAL | OPEN | DEFERRED/DECIDED | OWNER | IN PROGRESS | Total |
|---|---:|---:|---:|---:|---:|---:|---:|
| P0 | 11 | 2 | 3 | 3 | 0 | 1 | 20 |
| P1 | 33 | 19 | 13 | 1 | 7 | 17 | 90 |
| Total | 44 | 21 | 16 | 4 | 7 | 18 | 110 |

## Open after audit

The list follows backlog section order and includes active assignments and owner decisions. The individual rows give the code references and acceptance checks.

| Section | Remaining work |
|---|---|
| P0 · Cryptography | Hybrid daily Pen handshake and dual-signature Stable updates. |
| P0 · Performance | macOS renderer measurements and folded-child render proof (04–05), git status concurrency (06, cc-07), cards over mux (07). |
| P1 · Merge and release | Rebuild and distribute the native phone proxy with device seek/first-frame proof. |
| P1 · Host and self-hosting | Finish the spawn/descriptor audit, demonstrate a Windows remote thread, verify live Codex goal handling and child wakes, and serialize checkpoint/delete/restore. |
| P1 · Thread UI and composer | cc-04’s eight desktop checks, remaining PR tracking/error and person-facing event work, and the bot handoff decision. |
| P1 · Pull requests | Complete detail reads, guide/stack operations, provider checkout and phone link/presentation gaps. |
| P1 · Fleet | Confirm the dispatch-skill default, deploy and reboot-test model proxies, decide whether to instrument the reported port exhaustion. |
| P1 · Cryptography | Hybrid identity and sleep-envelope migrations; owner inventory of external fleet keys. |
| P1 · Mobile experience | QUIC, Rust core, binary VT/RPC, relay migration, encrypted approvals, release-device latency gates and managed project identity. |
| P1 · Git and PR lifecycle | cc-07’s pull/push and commit views, helper-backed PR creation, cc-11 handoff, metadata projections, watch policy, rollback decision and mobile push. |
| P1 · Threads on another machine | cc-11 workspace/action routing and the hub discovery/trust decision. |
| P1 · Release packaging | cc-06’s Linux package and platform checks, owner signing credential/NSIS cleanup, cross-platform hc/CUA and Linux libatomic. |
| P1 · Performance | Daemon streams, helper/ledger storage, cache budgets, large-launch paging, Linux limits/stat, reconnect proof and shared-gateway decision (01–03, 05, 07–09). |

## Independent light check

A fresh gpt-6.1-terra (xhigh) reviewer approved after checking squash ancestry and current assertions for ten DONE rows. The sample covered the seven P0 thread-state/control rows and three P1 phone rows (inline tool images, first-send mount stability and the single status capsule). Heading order and both row counts matched the base.

NOT RUN: product builds, runtime tests, new device or performance measurements. Results attributed to earlier lanes are historical.
