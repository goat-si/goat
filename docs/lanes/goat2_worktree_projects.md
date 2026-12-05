# goat2_worktree_projects

Owner bug 2026-12-05 (phone screenshot 18:37 KST): the phone's Projects picker listed 113 projects, mostly lane worktree
folders (`goat2_w3_cua_perf_recla-f81377ba265f611b`, ...), "goat2" twice and the home folders `jun`, `ubuntu`,
`codex`; the desktop project list was the same.

## Where the rows came from

- A GOAT 2 host files a thread under a registered project only: `Projects::containing`
  (crates/goat2-host-projects/src/projects/service.rs:704-741) already maps a linked worktree to the project of its main
  checkout, but on a host where goat2 is not a registered project (the cloud lane VMs have no `projects.json` at all;
  every card there has `projectId: null`) nothing holds it.
- The phone's shell projection turned every distinct cwd of such a card into a project of its own
  (packages/v1/client-runtime/src/goat2/shellProjection.ts `folderId` = `goat2-folder:<cwd>`, and shellMethod.ts
  `goat2-folder:remote:<node>:<cwd>` for relayed cards). Each subagent launched into a lane worktree, each nested
  worktree and each home-folder thread made one more "project".
- The desktop Projects view did the same with folder names (seam goat2/sidebar ThreadSidebarProjectsView.tsx fallback
  buckets `folder:<last cwd segment>`, cardShell.ts `projectFolderOf`).
- Synthetic folder projects had no repository identity, so GOAT 1's grouping could not merge the same repository across
  machines, and two "goat2" rows showed with no machine label.
- No project record on disk is involved: in GOAT 2 a project record is written only by an explicit create, clone or
  open-folder (service.rs `create*`, `open_folder`; callers part5_ops.rs, clone_tracker.rs, projects/frames.rs);
  `thread.launch` never writes one. The rows are derived from cards on every snapshot, so once the derivation is fixed
  the stale rows of finished lanes disappear by themselves. No host prune is needed.

## GOAT 1 (916b5ccc1b2)

- A linked worktree counts toward its main checkout: apps/server/src/project/AgentSessionScanner.ts:213-250
  (`resolveDirectoryProjects`), with the main checkout read from git's common dir in
  AgentSessionGitIdentities.ts:125-160 (only a common dir named `.git` sits inside its main checkout; a bare repository's
  worktrees stand alone).
- A launched thread always names a project (apps/server/src/mcp/ThreadLaunchMcpService.ts:377-389
  `resolveProjectId`), so a worktree never becomes a project of its own.
- Threads outside every project sit in the Scratch project, shown as "No project": ManagedProjectFolders.ts:5,
  packages/client-runtime/src/state/projectGrouping.ts:14 (`SCRATCH_PROJECT_SCOPE_KEY`), :423-449 (label "No project"
  when `groupScratchProjects`), apps/web/src/hooks/useSidebarProjectGroups.ts:41.
- Same repository on several machines: one group by repository identity (projectGrouping.ts:120-167, :363-450), its
  machines named on the row (apps/web/src/components/ProjectEnvironmentBadge.tsx:12-23, "On <machines>" / "Also on";
  mobile apps/mobile/src/features/threads/NewTaskRouteScreen.tsx:507-512 "N workspaces").

## What changed (TS slice)

- `@goat2/contracts-rs` folderPlacement.ts (new, shared by phone and web): a card without a project is placed under the
  main checkout its host reports (`ThreadCard.checkout.mainRoot`, host slice below), or "No project" when the host says
  the folder is in no git work tree. From a host that does not report it yet: "No project" for an empty folder or a
  home folder (`~`, `/Users/<u>`, `/home/<u>`, `/root`, `C:\Users\<u>`), else the folder itself.
- Phone shell (client-runtime shellProjection.ts / shellMethod.ts): one folder project per main checkout per machine
  (`goat2-folder:<mainRoot>`, relayed `goat2-folder:remote:<node>:<mainRoot>`), one "No project" (`goat2-folder:~`,
  root `~`, the web's no-project folder). A card whose checkout a registered project holds shows under that project
  (same rule as `Projects::containing`), and the live stream re-places such cards when the host's projects change.
  Folder projects carry a stand-in repository identity from the card's `repositoryKey`, so GOAT 1's grouping merges a
  repository's checkouts across machines. Search hits name the same folder project.
- Phone list (apps/mobile state/projects.ts): the "No project" folder is read as GOAT 1's Scratch project (only the
  project list sees the `~` scratch root; the server config still offers no Scratch start), so the Projects sheet shows
  one "No project" row and the new-task picker leaves it out. The Projects sheet names the machines of a row that spans
  several machines or shares its name with another row (projectFilterLabels.ts).
- Desktop Projects view: folder buckets by machine and main checkout (`folder:<root>`, `folder:@<node>:<root>`), the
  machine named on another machine's bucket, and one "No project" bucket last (replaces "Other threads").
- New text: "No project" (phone catalog key 29d8f46d9cf75b32, web `sidebar.projects.noProject`), 9 locales, wording
  taken from the existing web `settings.archived.noProject`.

## Decisions (following GOAT 1, no owner decision needed)

1. "Other folders" is GOAT 1's equivalent, "No project" (the Scratch project), one group across machines as GOAT 1
   groups Scratch (`groupScratchProjects`).
2. Same repository on several machines: GOAT 1's default "repository" grouping makes it one row, labelled with its
   machines; with "separate" grouping (or no known repository) each machine keeps its own row, each labelled with its
   machine. Either way there is at most one "goat2" per machine.
3. The desktop view labels buckets of another machine's threads with that machine (GOAT 1 marks remote members the
   same way); this machine's buckets carry no label.
4. Placement fallback for hosts that do not report checkouts stays conservative (home folders and empty folders only);
   worktree folders from such hosts still merge into their repository's row through GOAT 1's identity grouping.

## Host slices (Desk B)

- H1 `ThreadCard.checkout`: the owning host serves, in memory beside `repositoryKey` (core/repository_keys.rs), the
  main checkout of each card folder from `git rev-parse --show-toplevel --git-common-dir` (common dir named `.git`:
  its parent; bare repository: the worktree's own top level; no work tree: `checkout: {}`; folder gone: absent).
- H2 managed worktree lifetime when the repository is not a registered project (coordinator 2026-12-05): see the READY.
