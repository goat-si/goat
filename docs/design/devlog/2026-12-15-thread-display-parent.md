# Move a sidebar subtree and page large launch groups

## Design review D-1 · 2026-12-15

C4, inspected at goat2 f93cddacd246. GOAT 1 bd37d35b333b folds through recursive row rendering
(apps/web/src/components/LegacySidebar.tsx:1079-1135). Keep its attention, route and fold rules.
GOAT 2 currently nests child renders inside one virtual item
(apps/web/src/sidebar/ThreadSidebarList.tsx:582). Its partition sorts siblings again at
apps/web/src/sidebar/sidebarPartitionCache.ts:629 after packages/client-runtime/src/state/launchFold.ts:264.

### Durable edge and authority

- Add optional `organizedParentThreadId` to ThreadCard and ThreadChanged in goat2-contracts.
  Missing means legacy launcher on cards and unchanged on patches. A string selects a same-machine
  display parent. Explicit null means top level even for a launched thread. Preserve this distinction
  through serde, generated TS/schema, goat2-thread-store fold and card snapshots. Old cards require
  no rewrite. Older UIs can ignore the field. Unsupported commands must fail visibly.
- Route a closed, keyed `set_thread_parent` frame (threadId, required nullable parentThreadId,
  machine) through normal WS command receipts and peer routing. MCP `thread.organize` adds
  `reparent` (required nonempty parentThreadId) and `unparent` (forbid parentThreadId).
  Require clientRequestId for these actions. Keep caller-scoped replay and payload conflict checks
  including destination across local, outside-client and peer calls. Preserve run fences, token
  capability, source ownership and runtime ceiling. Check destination visibility and ceiling
  separately on the owner including worker launch restrictions. Reject cross-machine edges.
  Never derive privileges, task ownership, wake, bot or decision routing from this edge.
- One owner-side mutation path for every entry point. Serialize competing moves through validation
  and commit to prevent reciprocal races. Check current source and target, reject archived, hidden
  side chats and subagent-only rows. Walk indexed cards from the target via organization override,
  local launch or hidden subagent owner. Fail closed on missing ancestors, unresolvable remote
  ancestry, self, repeated IDs or excessive depth (256). No descendant scan. Keep authorization
  valid at commit, respecting store lock order. Unparent needs no ancestor lookup and repairs stale
  links. Use one decided ThreadChanged append and the normal single card broadcast for a change,
  zero for a no-op. Never write parent, launchedBy or any descendant. Reads cost O(depth), writes O(1).

### Sidebar and scaling

- In apps/web/src/sidebar project the override only for the display fold. Preserve identity,
  delegated work and actual launch metadata. Guard the searchable menu and drag hover/drop using
  current machine-scoped cards and the same ancestry checks. One click moves to top level. Separate
  row nesting from project, section, file and pinned reorder targets. Report host errors.
- Reuse the cycle-safe launch forest and bottom-up priority lift. Keep unseen, attention, running
  and dot summaries through nested groups, missing/filtered parents and active route reveal.
  Cache per-parent ordering and summary by membership, order inputs and state. Invalidate on moves,
  visibility and state changes, reuse unchanged families, avoid both duplicate sibling sorts and
  recomputing collapsed pages. Keep caches bounded to current data.
- ThreadSidebarVirtualList consumes depth-first flat entries with stable scoped keys and depth.
  Each parent keeps its compact fold toggle. Children and paging controls are separate virtual
  items. Preserve initial five, +50 pages, attention exemption, route ancestors, selection, scroll
  anchor and collapsed-subscription hints. Keep grouped views functional. No host cursor in this
  slice. All cards already feed subscriptions, attention, search and routing. Omitting cards would
  need a second consistency protocol for summaries and active paths without reducing mounted rows.

### Proof and delivery

Red first in host-core, host-mcp-dispatch, host and Web. Exercise 1,500 cards including 1,119
direct children and a 191-thread subtree, single write/event, replay/rebuild, denied calls,
conflicts, racing cycles, unparent, cache reuse, nested paging and bounded real Chromium DOM.
Capture light/dark before and after with menu. Regenerate contracts, sync translations and run
affected locked tests and Clippy with warnings denied, fmt, manifest layers, Web unit/browser,
catalogGroups, recursive typecheck, oxlint, i18n, ratchets, Web production entry budget,
discipline and diff checks. Keep prompt ≤15,129 bytes and host-core ≤91,495 lines by putting
policy in host-ports and extracting existing cohesive logic as needed. No budget increases.
Independent D-1 and final SHA reviews must have zero P0/P1 before implementation and publication
respectively. One push, Ready PR with screenshots or origin handoff, no labels or merge.

## Integration · 2026-12-15

- Independent design review of 8a098af39d passed with zero P0 or P1 findings. Added both
  recommended checks, a one-root far route in Chromium and a destination change at commit.
- Implementation checkpoint 39efe178f5. The host serializes moves, holds the destination
  publication lock, and walks indexed ancestors in the source write decision. Extracted direct
  pin and archive decisions to goat2-host-ports to preserve the host-core ceiling. The UI keeps
  pinned rows in their section. It virtualizes Activity rows, caps visual indentation at four
  levels and keeps full depth for navigation. Grouped views retain their existing paging.
- Observed RED on f93cddacd246 with the new browser fixture. Grok Bot stayed visible at root
  after the move. The baseline thread_actions binary rejected set_thread_parent. Baseline
  contract probes rejected reparent and dropped explicit null. A combined RED run was
  interrupted and its retry overlapped implementation. The separate probes used the old library.
- Observed in integration with `pnpm --filter @goat2/web test:browser threadDisplayParent`
  that the picker, nested collapse and expansion, menu detach and row drag all pass. The
  1,119 existing children become 1,120 direct children. The moved group retains 191.
  `pnpm -r --workspace-concurrency=2 typecheck` and `node apps/web/scripts/check-entry-bundle.mjs`
  passed. The first host scale run counted one bootstrapped card beyond 1,500, so filler
  now accounts for the starting inventory. Both host race tests passed.
- The follow-up removes the superseded closed-group cache, uses precomputed attention
  counts for page selection and handles older peers refusing new organize actions.

NOT RUN: release-wide CI and merge are outside this delivery. Exact-head results belong in
the PR verification record.

## Review fixes · 2026-12-15

Independent review of f6f4a5206e found a P1 remote authorization race and two P2 issues.
Observed with the new remote_dispatch_pen2 tests before the fix, an ended caller advanced
the peer sequence from 5 to 6, and a second trusted peer inherited the first peer's
receipt. The history policy wait now precedes final run, mode, Plan and brain checks,
and the owner scopes UI receipt keys to the authenticated peer. The regression pauses
at the policy check, ends the caller and requires an unchanged destination log.
The plain sidebar also reproduced six indents for six levels. Both renderers now share
the four-level cap. The virtual layout test fixture lives in the Web test directory.

The first integration pass ran 291 Web unit, 45 runtime and 14 Chromium cases with no
failures. The host scale test passed with exactly one change and one notification.
The ratchet check found an unwired cache, a test-only fixture outside the test directory,
two lock expectations and a file over 1,000 lines. Removed the cache, split the fixture
out, and made unavailable locks return errors. No cap changed.

## Integration with project sections

Merged goat2 8f523c4000 at c99117fdab. The Projects view recomputes counts and dots
only for groups split by section visibility. The peer race and receipt tests now pass.
Observed 271 passing Rust cases, one existing ignored store benchmark, 300 Web unit,
45 client-runtime and 15 Chromium cases. Clippy, fmt, layers, recursive typecheck, lint,
catalogs, discipline, diff and ratchets passed. The split bot route exceeded its gzip
limit by 1,131 bytes. An entryIsolation test traced two static edges from the split
column through surfaces.threads.ts to ThreadSidebarList. Moved the shared column
exports to surfaces.threadColumn.ts. The graph test now passes.
