# Mobile: New folder in the Files viewer and Add project browser (#5382)

## Goal

The phone app gets the New folder action that #5366 gave the web and desktop app, with the same host commands and
refusal wording:

- **Files viewer** (thread workspace tree, phone screen and tablet file navigator): a New folder action opens a sheet
  with one name field. Create sends `workspace_create_directory {cwd, threadId, relativePath}` (`a/b` makes both), an
  empty name closes the sheet, a refusal (`invalid_name`, `already_exists`, `workspace_path_outside_root`, ...) stays
  under the field so the name can be fixed. After creating, the tree refreshes, opens the parents and highlights the
  new folder.
- **Add project folder browser** (Local folder and clone destination): a New folder row opens the same sheet for the
  folder being browsed. Create sends `create_directory {parentPath, name}` and the browser moves into the new folder,
  so the next step is Add project.
- `scripts/surface-parity.json` drops `tracked:#5382` for `client:workspace_create_directory` and
  `client:create_directory`.

## Baseline & Audit Evidence

Baseline `origin/goat2` 7df4a530669 (2026-12-12). Branch `goat2_mobile-new-folder`.

Observed by reading code at the baseline:

- Host contract (#5366, squash b9bc54cdd4a): `workspace_create_directory` answers `value.workspaceDirectoryCreated
  {relativePath}`; `create_directory` answers `value.directoryCreated {name, fullPath}`
  (`packages/contracts-rs/src/generated/CommandValue.ts`). Refusal reasons in
  `crates/goat2-host-assets/src/files/file_io/create_dir.rs` plus the workspace path resolver's
  `workspace_path_outside_root` / `resolved_path_outside_root`.
- Phone policy: both frames need `filesystem:write`; `create_directory` with `machine` is local-UI only
  (`crates/goat2-host-ws/src/ws/phone_policy.rs`, test `a_phone_makes_a_new_folder_only_on_its_own_host_with_filesystem_write`).
- Remote threads: `REMOTE_THREAD_OPS.workspace_create_directory = OWNER` (`packages/contracts-rs/src/remoteThreadOps.ts`),
  so `scopeRemoteThreadCommand` in `packages/client-runtime/src/goat2/wire.ts` rewrites a `goat2-remote:` thread id to
  the owner's id and machine. Its `REMOTE_PANEL_TYPES` gate (refuse when the host lacks remote panels) does not list
  the new frame yet.
- Web reference: `apps/web/src/files/newFolderErrors.ts` (reason to sentence, quick name check),
  `apps/web/src/files/hostFiles.ts` `createWorkspaceFolder`, `apps/web/src/palette/command-palette/paletteGroups.tsx`.
- Mobile has no client for either frame. Newer phone-only host calls use `goat2.*` session methods
  (`packages/client-runtime/src/goat2/session.ts` `goat2Methods`) reached from a `src/state/` command
  (`apps/mobile/src/state/scopedUsageLedger.ts`).
- Mobile Files tree: `apps/mobile/src/features/files/ThreadFilesRouteScreen.tsx` (`ThreadFilesTreeScreen`, header
  `ThreadFilesHeaders.tsx`), tablet pane `thread-file-navigator-pane.tsx` (Android header `FilesHeader.tsx`), tree
  state `useFileTreeEntries.ts`. Add project browser: `FolderBrowser` in
  `apps/mobile/src/features/projects/AddProjectScreen.tsx`, navigation in `use-browse-path-input.ts`.
- Layers (`scripts/frontend-layers.json`): `src/state/`, `src/components/`, `src/lib/`, `src/i18n/` are mobile kit,
  so a shared sheet and command there add no feature-to-feature edge.

## Decisions

- Class C3 (client runtime + two mobile features + i18n). The wire contract and host behavior are unchanged.
- Client: `goat2.workspaceCreateDirectory` and `goat2.createDirectory` session methods, no v1 RPC schema. The method
  names, inputs, frame builders and answer readers live in `@goat2/client`
  (`packages/goat2-client/src/appState/newFolder.ts`, export `@goat2/client/new-folder`); the two wire calls join the
  existing `registerGoat2WorkspaceMethods` in `packages/client-runtime/src/goat2/workspaceMethods.ts`. A first cut put
  them in a new client-runtime file, which `pnpm check:ratchets` refused (`client-runtime-nonshim-prod-files`
  465 / 464, the Part 13 countdown). `workspace_create_directory` joins `REMOTE_PANEL_TYPES` like
  `workspace_write_file`, so a remote thread's New folder is refused with "Update GOAT 2 on the paired host" when that
  host does not forward panels.
- Mobile: commands in `apps/mobile/src/state/newFolder.ts`; reason-to-sentence and the quick name check in
  `apps/mobile/src/lib/newFolder.ts` (same reasons and wording as the web); one `NewFolderSheet` in
  `apps/mobile/src/components/` used by both features (DESIGN.md §10.2: creation uses a bottom sheet).
- Files viewer: the action shows only for a thread (the host resolves the thread's own folder), with
  `filesystem:write`, on the workspace root tree. The field starts with the selected file's folder (or the selected
  folder) followed by `/`, as the web header button targets it; the person can clear it to make the folder at the top.
  The folder route of `ThreadFileScreen` (a folder that may sit outside the workspace) keeps no New folder action.
- Add project: the row shows when the session has `filesystem:write` and a folder is being browsed. The field starts
  with the typed last segment when it matches no folder there (the web palette's `New folder “name”`). After
  creating, the browser navigates into the new folder through `navigateToBrowsePath`, which keeps a clone's pinned
  directory name.
- Translations reuse the web's `files.newFolder.*` wording in every locale (Korean moved to the mobile catalog's -요
  endings). Two strings are mobile-only: the nested-name hint and "This connection cannot make folders."
- The quick name check refuses any separator in an Add project name as invalid; the web shows "has to stay inside
  this workspace" for a leading `/` or `~` there, which does not fit a browsed folder.
- Existing suites that import the Files screens or Add project (`ThreadFileScreen.folder`, `thread-file-navigator-pane`,
  `AddProjectScreen`) mock the new hooks: the sheet imports `react-native-screens`, which loads the real
  `react-native` outside their mocks.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile-new-folder` | issue #5382 lane | client runtime, mobile Files viewer and Add project, i18n, parity manifest | in progress (2026-12-12) |

## Verification Proofs

On the working tree of `goat2_mobile-new-folder` (base 7df4a530669), 2026-12-12:

- RED first: `vp test run src/goat2/newFolderMethods.test.ts` (client-runtime; the suite is now
  `workspaceMethods.newFolder.test.ts`) failed on the missing module; with the
  methods in place and before the `REMOTE_PANEL_TYPES` change, 8 passed and 1 failed (a remote thread's New folder was
  forwarded to a host without remote panels). The four mobile suites (`src/lib/newFolder.test.ts`,
  `src/components/NewFolderSheet.test.tsx`, `src/features/files/useWorkspaceNewFolder.test.tsx`,
  `src/features/projects/use-browse-new-folder.test.tsx`) failed on their missing modules.
- GREEN: client-runtime `vp test run src/goat2` 647 passed (`workspaceMethods.newFolder.test.ts` 9: frames,
  nested `a/b`, `invalid_name` / `already_exists` / `workspace_path_outside_root` pass-through, missing answers,
  remote routing gated on remote panels, session registration). `@goat2/client` `vitest run` 208 files, 2008 passed.
- Mobile `vp test run --project unit --project react src/i18n src/lib/newFolder.test.ts
  src/components/NewFolderSheet.test.tsx src/features/files src/features/projects src/state`: 116 files, 772 passed
  (catalog contract included). Mobile-wide guards (`src/dependency-graph`, `startupModuleGraph`,
  `reactCompilerCoverage`, `hermesRuntimeSafety`, `hermesBuiltins`, `colorClassCoverage`, `freezeGuard`,
  `platformExportsCoverage`, `legendListGuard`): 9 files, 1960 passed.
- `pnpm --filter @goat2/client-runtime --filter @goat2/client --filter @goat/mobile typecheck` exit 0;
  `pnpm -r typecheck` printed no `error TS`.
- `pnpm check:ratchets` exit 0 (`client-runtime-nonshim-prod-files` 464 / 464, `mobile-unsafe-dynamic-imports`
  92 / 92, `frontend-layer-allowlist` 1948 / 1948, React Compiler bailouts 0, non-null assertions 0).
- `pnpm check:frontend --changed origin/goat2`: 0 new, 0 added to the allowlist.
- `node scripts/check-surface-parity.ts`: 0 findings with both `tracked:#5382` entries dropped (its two notes name
  entries this branch does not touch).

NOT RUN: a paired GOAT Dev host on the iOS Simulator (the coordinator runs the Release Hermes Simulator proof and the PR
Evidence upload on the exact head); Android emulator; the full mobile `vp test` run.

## Open Gaps

- Release Hermes iOS Simulator proof and PR Evidence upload on the exact head: the coordinator runs it after the PR
  opens (`apps/mobile` production UI changed).
