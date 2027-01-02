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

### Batch 20 remote parent

- The remote parent assertion at `apps/web/src/threads/threadStateParity.test.tsx:555` failed on both `76446c712170d86ab9d7b403c2e36ba676c0f411` and `d2bc210b7a076f3f6579bfc54a5060307b8caf4c`. The test mounted the lazy export from `surfaces.threads.ts:29` without the Suspense boundary used in `ThreadMode.tsx:702` and queried the initial render.
- Mirror the production boundary and let React commit the imported section before querying the buttons. The original assertions still require an enabled remote parent, opening its machine-scoped key and displaying its child. All six tests in `pnpm --filter @goat2/web test src/threads/threadStateParity.test.tsx` passed locally after the test change. Keep the first-frame split and verify both heads and the failing train composition.

### Review of pending work and provider identity

- Independent review of `dde27f272537c43fc1551f7caa61e7fa28bbf4e0` found that a pending child could inherit a historical run, a request could mark two rows sharing a task id and a plain ACP completion could lose the selected registry key. Three assertions in the existing workflow and projection suites reproduced all three. A further test caught a duplicate during subsequent history recovery.
- Keep Stop scoped to an explicit live run. Use a workflow parent's run for membership only. Consolidated native agents retain their pending requests, while distinct members use the request's run. An unresolved request keeps its member in the waiting group until resolved. Carry a unique registry only across the same task, item and run and discard it on reset. Recovery and current items use the same identity.

- Review of `d96dde5efd369abe412eb9e25f53da968b565745` added three ordering cases. A detached page that reused an id dropped an older open request, a later run displaced a workflow member’s detail address, and an ACP end arriving before the live list update lost its driver. All three failed before the fix. Preserve the latest item per run in recovery, use those scoped records for workflow details, and keep the resolved wire driver on stored items in both paths.

- The follow-up review on `c2ebbec04a5700e4f4ac8497a96c453ed4c3a633` reproduced one extra approval only when a page boundary changed the recovery order. Request matching now sees original item identities before consolidation. The latest row never inherits a first item from another run. The single-page and split-page tests returned the same one pending agent after the fix, and all 95 tests across the four agent data suites passed.

- Review at `0c7280e7f7cd7d995d3d73b32593e4259b982ece` reproduced a pending approval on an earlier running item and a conflicting first item in a host summary. Match each observed call before selecting the newest one. A summary’s thread-wide first item is useful only if neither request nor parent has a direct match. Both assertions failed before the correction and the 95 agent data checks passed after it.

## Right Agents panel

- Stacked on `96e72796410b5b3080ac9f20d6ef0c17086f4748`. The shared thread and bot panel now mounts the active worker graph in the Agents tab, preserving the native full view. Active rows keep their nearest visible ancestor, label any omitted parent and use solid launch or blue dashed subagent connectors. Existing client controls handle keyboard focus and the return to history.
- The local panel review caught flattened subagent branches, missing held history, repeated external history opens, detail navigation into past workers and an ambiguous waiting label. Keep active subtrees, count scoped held pages, fetch them while the list is visible, advance selection on repeated opens and restrict live detail navigation to active workers. Idle cards with a settled outcome no longer stay live due to a stale request marker. The browser regression first showed one worker left after all thirty stopped.
- `?fake=agents-native&graph=1` seeds the regular demo host with 190 past workers, two launches and three subagents. In the existing browser suite the right Agents panel renders five actionable nodes, no history rows and three filtered nodes. The test visits a nested detail, checks focus restoration, searches for a past failure, reopens history and opens the launch. The stopped swarm exposes history from the empty graph.
- Local verification passed 291 web unit tests, 17 client tests, 81 Chromium tests, web/client type checks, the changed frontend check, nine-language catalog, parity, ratchets and discipline. Inspected the regular web app in Light and Dark at 1440 and 390 pixels. The graph scrolls inside the narrow panel.
- NOT RUN: Stage 2 train and release gates. The coordinator owns landing.

### Panel follow-up

- Review of `60a9060fc43cd54255def2f3f656cfac2e3791f7` and `78d36eb02b76c7532492ed68ba14d2918feb4b38` found that a worker ending during detail could switch the stepper to old results. The regression failed before the navigation change, then passed. The panel requests only one remaining page at a time while history is shown.
- The data base is now `6d28f061b1023e15a66efcbe7b5b9854f7c5d5be`. A selection from Previous agents returns to history. The Stop tooltip and accessible name identify the current thread's subagents when launches or their descendants are visible. Preserve the existing command scope in `crates/goat2-host-core/src/core/stop_agents.rs:110–123`. Both regression assertions failed before these changes, then 5 unit and 10 browser tests passed.

### Deferred panel and native view

- Integrated `dde27f272537c43fc1551f7caa61e7fa28bbf4e0` via `c14553068aa768358524a404757354384a5f6005`. All graph rendering, native detail and history recovery now share the panel import. The thread header still selects the current native entry and total, even when the panel is closed. A restored native view starts recovery before looking for an unlisted agent.
- Verified with the restored Full View case, paging and transcript tests (10 browser checks) and all seven workflow end-to-end checks. The original graph and relationship tree can be located by module in the bundle report from `node apps/web/scripts/check-entry-bundle.mjs --report <file>`. The coordinator owns the Stage 2 run.

- Compared the corrected stack at `a1138681303a370bbdda3d446e3e020ad928e87f` against two train trees locally. On the original failing `c8b0d1e61cc6690a60d43d465d79627fdc815b13`, first-frame gzip for split bots fell from 2,481,659 to 2,476,815 bytes and threads from 2,689,027 to 2,674,130. Adding the two PRs to the landed train `0bcbb62fd15c977de4e136cfb889cf93d3c2127c` reduced them by 2,216 and 12,705 bytes. Both combinations passed the bundle check and 30 focused tests. Removed the old generic selector after moving its only caller to the panel selection hook.
- Independent visual review found a 28px-wide Stop target on narrow panels. The 340px browser regression failed at 28 against the 44px minimum before the CSS correction. All ten ThreadMode agent tests passed after it, including the check for horizontal overflow outside the graph canvas.

- Stacked on reviewed data `d96dde5efd369abe412eb9e25f53da968b565745`. Closed-tab restoration now forwards the prior History selection. The original shortcut assertion reopened a bare Agents tab. The graph reads the same one-second publication as the agent projection. A card-only update can wake the graph without publishing a changed agent list. The store tests exercise 30 changes and a subsequent independent card publication.

- Review of `354cb6d9594ed4f4436ab96fe61a7aef31433f58` found that the toolbar history toggle bypassed closed-tab state and small interface fonts reduced the narrow Stop button to 33px. Both assertions failed in the mounted panel before correction. Store the view in the owning tab, keep the source thread for side chats, and retain at least 44 CSS pixels at both font sizes. The detail, graph and virtual list share the same Stop icon. Replayed the workflow suite on the production build with Vite preview after a temporary static server reset concurrent module requests. All seven checks passed.

- Data head `d1ed15240ffb8fd81f04809533e958a98f3fee23` passed its independent review. The panel review on `ceb260c06c20e7af502d5ffff1c443e7783f5e93` found that the rem-based breakpoint could still shrink Stop at a width of 384px. The minimum now applies independently of the breakpoint. The browser regression exercises widths 340, 384 and 540 at default and minimum font sizes. It failed at 28px before this correction, and all ten tests in the mounted thread suite passed after.

- Production review on `c6ee32b30d734a53ca56c069ed37b82146642864` measured the History Stop control at 12px. Tailwind had no source for its new width. Registered the graph and surface in the seam list, with the workflow row registered on `76446c712170d86ab9d7b403c2e36ba676c0f411`. The new History assertion failed at 12px, then the ten mounted browser tests passed.

### Real parents in the graph (2027-01-01)

- Base `bccea66027f51c224143ebcd2956177bbbbfa0f3`. The panel from #8134, landed in train #8190, dropped every inactive row and gave its active children to the nearest visible ancestor, usually the root. The “Parent thread” line on the card did not undo what the edge said.
- An inactive parent now stays while a worker below it is active, at any depth, on a transparent card without a timer. It follows the sidebar's rule: a finished turn reads Waiting while its own subagents run, otherwise it keeps its own status. It is not in the live counts, and a past worker on screen leaves the hidden count.
- “Subagents only” keeps a launched thread as the same quiet card when a subagent works below it. Lifting the subagent out of it drew the same false edge.
- A native agent whose `parentTaskId` has no record sits under a “Parent agent unavailable” card. An unmatched `parentItemId` does not count as missing: Pi sets it to its own tool call in the root turn.
- A thread whose parent card this client does not hold stays out of the graph, as before. Nothing it carries says which root it belongs to.
- The Details list and the history list read direct children or a flat list. The iOS and Android agent lists are flat rosters of one thread. None of them uses this code.
- With the original row builder, the new case in `project.test.ts` put every worker directly under the root and the mounted panel case found 8 cards instead of 10. Both passed after the change.
