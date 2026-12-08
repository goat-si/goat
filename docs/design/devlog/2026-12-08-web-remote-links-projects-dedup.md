# Web remote thread links and Projects folder dedup (audit P1-2, P1-5)

## Goal
From machine C, a bare `goat-thread://v1/<id>` link inside a thread on machine A opens the thread where it actually
runs (machine B, this machine, or A) instead of waiting forever on A. The Projects view lists one row per repository
per machine for project-less threads, and tells same-named folders of one machine apart.

## Baseline & Audit Evidence
Baseline `origin/goat2` f98ed2aaa4 (2026-12-08). Findings P1-2 and P1-5 of AUDIT-SAME-PEN-UNIFIED-UX (reported by
the coordinator lane).
- Inferred from code: `apps/web/src/host/threadIdentity.ts:158-160` @f98ed2aaa4 returned the source machine's key
  for any id seen from a remote thread, and `MarkdownThreadLink.tsx` opened it without a lookup, so a card held on B
  was never used and RemoteThreadPending waited.
- Inferred from code: `ThreadSidebarProjectsView.tsx` keyed fallback folder buckets by `folder:@<node>:<root>`, so
  cards of one repository with different roots (host-reported main checkout vs a worktree folder from before the host
  reported it) listed twice under the same name.

## Decisions
- Bare Markdown links get their own resolver (`resolveThreadLinkKey`): the source machine, then the one other
  machine holding the id (this machine included), else ask the host (`locate_thread`). Two other holders open
  neither (error toast, no lookup): the host's `locate_thread` answers "local" whenever this machine holds the id
  (`crates/goat2-host-ws/src/ws/locate_thread.rs` `locate`), so it cannot settle that case (review round 2 P1).
  This follows GOAT 1 `packages/v1/shared/src/threadLinks.ts:171-192`; the
  phone prefers this machine at step 2, which would open the wrong thread when this machine and B share an id
  (review round 1 P1).
- `resolveThreadOpenKey` (child rows in ThreadMode, turn thread cards) stays as it was: a hostless child of a thread
  on A runs on A, so a same-id card elsewhere must not win before A's card arrives (review round 1 P1).
- A failed lookup falls back to opening the source machine only when the host answers `unsupported`; any other
  failure shows the lookup error (review round 1 P2).
- Folder buckets merge per machine when cards share `repositoryKey` or a folder; key
  `folder:[@<node>:]repo:<key>`, else `folder:[@<node>:]<root>`. A merged bucket honours a collapse stored under
  any of its folders' earlier keys (review round 1 P2). Same-named buckets on one machine show the fewest parent
  folders that tell them apart (no native `title` tooltip: ratchet `native-title-tooltips`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_web_remote_links_and_projects_dedup | FIX-WEB-REMOTE-LINKS-AND-PROJECTS-DEDUP | P1-2, P1-5 | see PR (2026-12-08) |

## Verification Proofs
See the PR description for commands and results on the pushed head. New tests fail on the f98ed2aaa4 sources
(18 failures) and pass on the branch.
NOT RUN: browser or desktop app pass, full CI.

## Open Gaps
- RemoteThreadPending (ThreadMode) still waits on the source machine when its own `locate_thread` answer names
  another machine; it could open that machine instead. Not reachable from Markdown links after this change.
