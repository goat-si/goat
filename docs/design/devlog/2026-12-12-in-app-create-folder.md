# In-app New folder on every machine (Files panel and Add project)

## Goal

A person can make a new folder from inside the app, on this machine or on any machine of the fleet, without leaving
for a native file dialog:

- **Files panel** (right panel, thread workspace): a New folder button in the tree header and a "New folder…" item in
  the row context menu open one inline name field. Enter creates the folder (nested `a/b` allowed), Esc or an empty
  blur cancels, a refusal (name taken, invalid name, outside the workspace) is shown under the field and the field
  stays open. After creating, the tree refreshes, opens the parent and selects the new folder.
- **Add project** (Settings › Projects Add project card, and the command palette's folder browser): a New folder
  action creates a folder under the folder being browsed on the chosen machine and moves the browser into it, so the
  next step is Add. The native macOS folder dialog (`createDirectory`) and the existing "Create folder if missing"
  option are unchanged.

## Baseline & Audit Evidence

Baseline `origin/goat2` 5f0bf3c5672 (2026-12-12). Branch `goat2_feat-in-app-create-folder-everywhere`.

Observed by reading code at the baseline:

- No host frame creates a folder on its own. `workspace_write_file` creates missing parent folders of a file it saves
  (`crates/goat2-host-assets/src/files/file_io/write_file.rs` `atomic_write`, one `mkdir_at` per segment from a
  root held without following links); `create_project` with `createWorkspaceRootIfMissing` runs `create_dir_all`
  (`crates/goat2-host-projects/src/projects/paths.rs`) and registers a project.
- `browse_directory` is served outside the command path in `crates/goat2-host-ws/src/files/ws.rs` (reserved
  `clientRequestId`, blocking thread) and, with `machine`, travels as `PeerRpcBody::UiProjects`
  (`crates/goat2-host-peer/src/remote_projects.rs` allowlist, `crates/goat2-host-ws/src/ws/remote_projects.rs`
  sender, `crates/goat2-host-core/src/ws/remote_projects.rs` receiver).
- Workspace file frames with `machine` travel as `PeerRpcBody::UiThreadPanel` (`crates/goat2-host-peer/src/remote_panel.rs`
  allowlist, `crates/goat2-host-ports/src/ws/remote_panel.rs` machine helpers,
  `crates/goat2-host-core/src/ws/remote_panel/mod.rs` receiver, which checks the thread's folder with
  `validate_peer_thread_cwd(.., WorkspaceAccess::Write)`).
- The Files tree is the lifted `apps/web/src/components/files/FileBrowserPanel.tsx` (a shadow-DOM tree; right click opens
  the app's native context menu through `readLocalApi().contextMenu.show`).
- Add project UIs: `apps/web/src/settings/projects/AddProjectCard.tsx` (typed path + `browse_directory` suggestions,
  `machine` aware) and the palette browse (`apps/web/src/palette/command-palette/paletteGroups.tsx`, port
  `apps/web/src/palette/palettePort.ts`). `apps/web/src/components/AddProjectToMachineDialog.tsx` is a no-op seam in
  GOAT 2 (no UI to change).

Reference study (read only, other desktop agent apps; no code taken): the common shape is a folder picker request of
`parentPath + name` answering the created full path with a small error set (invalid name, parent missing, already
exists, permission denied, failed), gated per host so an older host never shows the action; and a file tree inline row
under the expanded parent with Enter/Esc, an IME composition guard, a refresh of the parent and the new entry revealed.

## Plan (wiring, four layers)

| # | Layer | Change |
|---|---|---|
| 1 | Core (assets) | `files::create_dir::create_directory(parent, name)` for Add project: parent resolved as `browse` resolves it (`~`, absolute only, Windows path refused off Windows), one plain name, created with one `mkdir` (never recursive, never over an existing entry) under the parent held without following links (Unix `anchored::open_root` + `mkdir_at`). |
| 2 | Core (assets) | `file_io::create_directory(cwd, relative)` for the Files panel: target through `resolve_write_target` (outside the root, the root itself, `.git` resolved or named, dangling links refused), each missing segment made with `mkdir_at` from the held root, the last one must be new (`already_exists`). Name rules shared with 1. |
| 3 | Core (assets) | Name rules, per segment (the Files panel splits a nested `a/b` on `/` and `\\` first and checks every segment; the Add project name is one segment): not empty, not `.`/`..`, no `/` or `\\`, no control characters, at most 255 bytes, not a Git metadata name; on a Windows host also no `<>:"|?*`, no trailing dot or space, no DOS device name. Messages never carry a path. |
| 4 | Contract | `ClientFrame::CreateDirectory { parentPath, name, machine? }` → `CommandValue.directoryCreated: DirectoryBrowseEntry`; `ClientFrame::WorkspaceCreateDirectory { cwd, threadId, relativePath, machine? }` → `CommandValue.workspaceDirectoryCreated: { relativePath }`. Closed decoders, doc comments state the refusals. Generated TS/schema regenerated. |
| 5 | Host (local) | Both frames are core commands (A-gate P1-1): the host's command dedupe answers a retry of the same `clientRequestId` with the first answer (no second create), other arguments on it are an `idempotency_conflict`; never under the command lock (blocking thread). Workspace variant resolves the thread's folder on this host (card must exist, workspace ready, `resolve_thread_cwd`, `known_workspace`), never the client's `cwd`, as `workspace_write_file` does; refreshes the search index. Cached replies keep no path and rebuild it from the retry's arguments, as a save's do. |
| 6 | Host (remote) | `create_directory` joins the `UiProjects` allowlist (mutating, request id bound to the Pen-proved peer like `create_project`); `workspace_create_directory` joins the `UiThreadPanel` allowlist (mutating, request id peer-scoped by the panel path) with `validate_peer_thread_cwd(.., Write)` then the core command. Two-hop `machine` stays refused. An older peer refuses the unknown frame; the UI shows the answer in place (intended UX, tested with a refusing demo machine). |
| 7 | Phone policy | `workspace_create_directory` → `filesystem:write`; `create_directory` → `filesystem:write` on the phone's host, local UI only with `machine`. |
| 8 | Client | `apps/web` sends the frames through `client.command`; the demo host (`apps/web/src/host/fake-host`) serves both for tests and screenshots. |
| 9 | UI: Files | `FileBrowserPanel` optional `onCreateFolder`; header button (`FolderPlusIcon`), context menu item, inline field; reveal of the created folder. `V1FilesSurface` wires it with the thread and its machine. Hidden for host-folder listings. |
| 10 | UI: Add project | `AddProjectCard`: New folder button beside Browse, inline name field (prefilled from a typed last segment), on success the folder field holds the new path. Palette: a "New folder “name”" row in the browse list when the typed name matches no folder; creates and browses into it. |
| 11 | i18n | New `files.newFolder.*`, `settings.projects.add.newFolder*`, palette strings in all 9 locales (`pnpm check:i18n`). |
| 12 | Tests RED first | Rust unit (name rules, nested, traversal, absolute, symlink escape, `.git`, conflicts, parent missing/file, Windows rules via a platform parameter), host integration (local frames through the real host, peer allowlists, phone policy), web unit/browser (Files panel, AddProjectCard local + machine, palette). |
| 13 | Evidence | Playwright Light/Dark before/after of the Files panel and Add project with the demo host; uploaded with `scripts/pr-evidence-upload.sh`. |
| 14 | Docs | This devlog; contract doc comments. |
| 15 | Defaults | No setting; the action is always available where the host serves it. |

## Decisions

- A-gate round 1 (Terra, FAIL, 3 P1): (1) a mutation served with a read reservation reruns on a repeat: both frames
  move to the core command path (dedupe, peer-scoped ids). (2) Windows has no descriptor walk: after a path-based
  `create_dir` the host canonicalizes the new folder and, if it is not where it was asked to be (inside the workspace,
  or under the canonical parent), removes it again (it is empty and new) and refuses (superseded in round 2 below). (3) Both variants check the real target and the real parent against
  the host data-folder guard (`InternalGuard`, workspace-confined purpose): only outside the data folder or inside a
  managed worktree, never the data root or the worktrees root itself.

- A-gate round 2 (Terra, FAIL, 2 P1), resolved in the plan without a third round (cap): (1) the in-memory dedupe
  is bounded and lost on restart: both frames join the durable command receipts (`is_durable_receipt_command`, 7 days,
  as `create_project`), so a retry after eviction or a restart replays the first answer; a crash between the create
  and the receipt leaves a retry that answers `already_exists`, never a second folder. (2) Windows: no create-then-
  check. Each folder on the way is held open with `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS` and
  without delete sharing (the folder and its ancestors cannot be renamed or removed while held), its final path
  (`GetFinalPathNameByHandleW`) must be the checked one, and only then is the next name created under it (a name that
  exists, a reparse point included, fails the create). Same pattern as host media's verified open. The independent final
  review re-checks the implementation; the Windows path runs in CI's Windows lane (NOT RUN locally).

- Two frames, not one: the Files panel is confined to a thread's workspace (write rules), the Add project browser is
  any folder the person can already browse (browse rules). Folding them into one frame would either weaken the
  workspace confinement or forbid the Add project case.
- host-core changes are additive: two execute arms, command classification lists, dedupe path rebuild and the two remote
  receiver arms. Nested create: intermediate folders made before a refused last step stay (as a save's do).
- No undo; no rename/delete (out of scope).

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_feat-in-app-create-folder-everywhere` | this lane | everything above | (pending) |

## Verification Proofs

(pending)

## Open Gaps

(pending)

