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

NOT RUN: implementation checks and reviews pending design approval.
