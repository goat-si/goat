# Remote sidebar row menu and RemoteThreadPending redirect (AUDIT-SAME-PEN-UNIFIED-UX P2)

## Goal
The sidebar row menu of a thread on another machine behaves correctly in a multi-machine Pen mesh: Copy > Thread
copies a link naming the thread's machine, Filter by project scopes to the project the thread shows under here, and
Project settings never opens this machine's Settings with another machine's project id. An open thread whose card has
not arrived (RemoteThreadPending) opens the thread where its own `locate_thread` answer says it runs.

## Baseline & Audit Evidence
Baseline `origin/goat2` 391aef7c0d (2026-12-08). Four P2 findings of AUDIT-SAME-PEN-UNIFIED-UX plus the open gap
recorded in `2026-12-08-web-remote-links-projects-dedup.md` (#4464).
- `apps/web/src/v1/seam/goat2/sidebar/threadMenu.ts` @391aef7c0d `threadLinkMarkdown` wrote
  `goat-thread://v1/<id>` for every card; pasted on a third machine the bare id resolves on that machine first.
- Same file, `openSidebarThreadMenu`: the project group was found by this machine's project refs only, so a remote
  card never offered Filter by project.
- Same file, `runThreadMenuPick` `project-settings`: opened `/settings/projects` with the remote card's
  projectId. `/settings/projects` is in `SETTINGS_DEVICE_ONLY_PATHS` (`apps/web/src/settings/settingsScope.tsx`):
  no machine scope exists for it.
- `apps/web/src/threads/ThreadMode.tsx` `RemoteThreadPending` read its locate answer only to pick a status line.

## Decisions
- Remote Copy > Thread writes `[Thread: <title>](thread:<node>:<id>)`, both parts URI-encoded: the form the composer
  writes for a remote thread chip (`packages/v1/client-runtime/src/goat2/commandMethod.ts`
  `renderMappedReadableReference`) and `MarkdownThreadLink` copies for a scoped link; it resolves on the named
  machine only. A local card's copy is unchanged. Pasted on the thread's own machine the link names that machine's
  node id; RemoteThreadPending's redirect below opens it locally.
- Filter by project for a remote card uses `remoteCardGroupOf`, the rule the list scope
  (`remoteScopedProjectKeysOf`) and the Projects view already use, so the filter keeps the row it was picked from.
  No matching group: no item, as for a local card without a project.
- Project settings on a remote card is disabled with the remote-action note (never hidden, as other unavailable
  remote actions), and its pick does nothing even if it comes back.
- RemoteThreadPending's key names a machine, so it moves only on proof that machine does not hold the id (review
  round 1 P1: two machines can hold copies of one id, and a silent move would send to the wrong machine's thread):
  - `remote` naming another machine: redirect only when this host's fleet lists the pending machine, it is not in
    `unreachable`, and `unreachable` is under its cap of 16. The host asks every fleet machine and reports each one
    that did not answer in time as unreachable (`crates/goat2-host-ws/src/ws/locate_thread.rs` `locate`, `probe`
    answers "not held" only on `thread_missing`), so the pending machine was asked and said no.
  - `local`: the host answers it from its own store without asking any other machine, so it proves nothing about
    the pending machine. The view opens the thread here only when the key names this machine itself
    (`findLocalFleetMachine`), which is the case of a remote card's scoped link pasted on its own machine; that
    redirect needs no lookup.
  - It stays on `remote` naming its own machine, `ambiguous`, `not_found`, failures and any answer without proof.
  The redirect replaces the history entry (`replaceNextThreadRedirect`), so Back does not land on the pending place
  and redirect again.
- A scoped link's id is decoded once (`parseComposerThreadLinkHref`); MarkdownThreadLink no longer percent-decodes
  it a second time, which opened `x/y` for an id `x%2Fy` (review round 1 P2).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_remote_sidebar_menu_and_pending_redirect | FIX-REMOTE-SIDEBAR-MENU-AND-PENDING-REDIRECT | 4 P2 fixes | see PR (2026-12-08) |

## Verification Proofs
New tests fail on the 391aef7c0d sources and pass on the branch: `threadMenu.test.ts` (remote copy, remote project
settings), `threadMenu.open.test.ts` (remote filter, project settings through the real menu wiring),
`RemoteThreadPending.test.tsx` (redirect to a machine proven to hold it and for a key naming this machine; stay on a
`local` answer, an unasked or unreachable pending machine, its own machine, ambiguous, not found; the round 2 cases
fail on the round 1 code), `MarkdownThreadLink.remote.test.tsx` (a copied scoped link with a percent-escaped id
opens that id), `history.test.ts` (redirect replaces the entry; fails with the history change removed). Commands
and results on the pushed head are in the PR description.
NOT RUN: browser or desktop app pass on a real multi-machine mesh, full CI.

## Open Gaps
- A remote project's settings cannot be edited from another machine: Settings > Projects has no machine scope.
- A pending thread whose machine was never asked (offline, not in this host's fleet) keeps waiting on that machine
  even when another machine holds the id; the person can open the other machine's row.
