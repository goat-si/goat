# Active workers in the right Agents panel

The approved panel opens with the current thread and active workers. A searchable list keeps older results, including failure details. The Details popover stays separate.

## Sources and plan

- Inspected `ebfcb0ba2d80caa34db1fedb7242155d744b4a15`, fast-forwarded base to `fdf5020d277546f37dc11bd88f3a2c9fbf56e843`. The panel at `apps/web/src/threads/thread-mode/agentsPanel.tsx:23` mounted the list from `apps/web/src/agents/AgentsSurface.tsx:131` on every open.
- GOAT 1 `bd37d35b333`, `apps/web/src/components/chat/ThreadRelationshipsControl.tsx:123–145,709–748` separates scoped navigation and subagent relationships. Preserve scope and keyboard navigation.
- Carries #8051 by @jkf87 at `423d2fdb798af3064aea6316f9f27a5e61f2d64e`. The horizontal connector in its earlier revision `9ac20c02e45` is at `apps/web/src/agents/WorkerGraph.tsx:82–94`.
- The first branch shares native recovery and lineage with existing consumers. The second will put the graph inside the right panel. Use the existing host cards, detached history pages and provider icons. No new transport or host action.

## Data and recovery

- `feat/agents-live-graph-data` replaces the parallel workflow projection with one fold and resolves parent task and item ids per driver and run. Both visible readers share a page walk until the last reader closes. Detached responses must match the machine, thread and supplied epoch.
- Compared with the previous production modules, the candidate tests reproduced duplicate reads, mixed run identities and missing recovered workflow members. Further regressions reproduced a snapshot keeping a recovered worker live after run completion and a different run hiding a terminal call. Match driver, run and item in both the live list and the workflow card.
- During development 219 web tests, 17 client live-work and paging tests and 19 Chromium tests passed. Both type checks, discipline, parity, frontend layers, i18n and ratchets passed locally. Browser tests use the installed headless shell via the repository override. The separate cxc absolute limits flag pre-existing sizes in ThreadMode and projectAgents. Measured against the base, both shrink.
- NOT RUN: train and release checks belong to the coordinator.

### Independent review of the data changes

- Review of `2b4b18a79d34a411d7d4151188b3901d83fc9a8f` verified the previous corrections and identified a pending approval lost when consolidating a member with its workflow. The member now shares the same scoped request match. The count was zero for one open request before the fix. The updated test checks both the open request and its resolution, and both owning suites passed 56 tests.

- On `96e72796410b5b3080ac9f20d6ef0c17086f4748` the second review identified an ACP call appearing twice during shutdown, lost item ids for stored members, and missing replay coverage after an already truncated snapshot. Three new assertions failed before the corrections and all 31 projection and workflow tests passed after. A one-page subagent read also failed its new check before implementation. All 21 focused client tests passed after. The host's existing full read uses the same page operation.

- Review of `04d29ed4ad4878b31538bbbd041b50cfaa10867d` and `18a0ea6861c8fb2dcf227a82ba2c709b6946511c` found that a delayed fleet identity could hide remote tasks and that trimming a transcript could lose a workflow beyond its replay cursor. The projection now observes the shared fleet feed and invalidates incomplete ranges as the retained window advances. Host caps and pending recovery have separate meanings.
- The new cases first reproduced duplicate registry rows, object-valued Stop reply mismatches and an old call replacing a live task with the same id. Keep the wire driver on commands and the scoped driver on internal keys. Preserve pending requests on the same logical worker and resolve aliases within their run. Match unnamed workflow attempts and completed members to their snapshot rows.
- The regression set grew in existing suites for cross-machine paging, stale epochs, late completion, duplicate ids, subscription lifetime and missing member data. No new test files. In development, 291 web tests, 17 client tests, 19 browser tests, both type checks and all six repository checks passed after these corrections. The panel change carries the waiting label for existing rows.
- Follow-up to `b35f64baf414bf5ce87be0cc275ed7e2eb5466c3` restored the workflow address used by the timeline for live and ending work. The reused and forked item assertions returned false with the old matcher. They now select only the matching local call and reject inherited work, mismatched runs, tasks, drivers and items. The focused web and client suites passed 291 and 17 tests.

### Batch 19 regression and first frame

- Reproduced the extra row at `apps/web/src/timeline/liveWorkFixture.test.ts:22` on the original stack ending at `9004ae314eae409832dc1e677ce167508c86c431`. The host in `crates/goat2-contracts/src/live_work.rs:43–50` makes the run and parent optional independently. The fixture's pending task has a parent and no run. Keep the original fixture expectation.
- Resolve membership by driver and parent task before folding repeated IDs. A known run must match. A child with no run may join only a unique workflow. An inferred parent can supply the grouping and start time but never a Stop target. The sidebar, projection and timeline now agree. Client and web regressions failed before the change, including an ambiguous parent with no run. The focused suites subsequently passed 36 client and 292 web tests.
- The build report at `a50f3a2dfd2` measured +3,067 gzip bytes for split bots and +2,543 for threads against `82004fa0459`. The panel was already deferred. Keep the synchronous child state for banners, load the relationship tree with expanded Details or Agents, and load the workflow card on its first timeline row. The seven workflow end-to-end checks passed, including Stop, resume, an agent detail, and narrow widths. The dev server also logged ResizeObserver warnings.

### Review of pending work and provider identity

- Independent review of `dde27f272537c43fc1551f7caa61e7fa28bbf4e0` found that a pending child could inherit a historical run, a request could mark two rows sharing a task id and a plain ACP completion could lose the selected registry key. Three assertions in the existing workflow and projection suites reproduced all three. A further test caught a duplicate during subsequent history recovery.
- Keep Stop scoped to an explicit live run. Use a workflow parent's run for membership only. Consolidated native agents retain their pending requests, while distinct members use the request's run. An unresolved request keeps its member in the waiting group until resolved. Carry a unique registry only across the same task, item and run and discard it on reset. Recovery and current items use the same identity.

- Review of `d96dde5efd369abe412eb9e25f53da968b565745` added three ordering cases. A detached page that reused an id dropped an older open request, a later run displaced a workflow member’s detail address, and an ACP end arriving before the live list update lost its driver. All three failed before the fix. Preserve the latest item per run in recovery, use those scoped records for workflow details, and keep the resolved wire driver on stored items in both paths.

- The follow-up review on `c2ebbec04a5700e4f4ac8497a96c453ed4c3a633` reproduced one extra approval only when a page boundary changed the recovery order. Request matching now sees original item identities before consolidation. The latest row never inherits a first item from another run. The single-page and split-page tests returned the same one pending agent after the fix, and all 95 tests across the four agent data suites passed.

- Review at `0c7280e7f7cd7d995d3d73b32593e4259b982ece` reproduced a pending approval on an earlier running item and a conflicting first item in a host summary. Match each observed call before selecting the newest one. A summary’s thread-wide first item is useful only if neither request nor parent has a direct match. Both assertions failed before the correction and the 95 agent data checks passed after it.
