# Artifact library on web: pages, counts and the project rows

## Goal
Web and desktop read the artifact library of [artifacts-library.md](../artifacts-library.md) page by page, and the thread
sidebar's "Artifacts (N)" rows stop reading whole machines.

## Baseline & Audit Evidence
Baseline: `goat2_artifacts_library_host` at `5d0cc0cbab6` merged with `goat2` at `c97eca55b22`. The merge had one conflict, two
`pub use` lines in `crates/goat2-host-store/src/artifacts/mod.rs`. Both stay.

- Read in code: `ThreadSidebarList.tsx` held the artifact list of this machine and of every machine a listed thread runs on,
  up to 20 requests of 100 for each, also while every project was collapsed.
- Read in code: `project_or_thread_project` gives an artifact the project of the thread that makes it.

## Decisions
- `packages/goat2-client/src/artifactLibrary.ts` has the host's rules for a view: match, order and title form. Live changes
  follow them between pages. A page's own records are taken as the host chose them.
- `artifactFacets.ts` holds counts on the machine's one subscription. Changes within 500 ms are counted once.
- The project rows take their number from one `artifact_facets` per machine, shared by all groups. Only an open group reads
  rows, five per project. A project outside the host's 50 largest is counted by itself.
- A machine without the library is still listed, up to its newest 2,000. That covers a connected host without
  `artifactLibrary` and another machine that answers `remote_outdated`.
- The viewer sends `artifact_mark_opened` once each time it shows an artifact. The quick actions menu archives and restores.

## Changed behaviour
- Rows are ordered by the last change, as the library is. They were ordered by creation.
- A group shows all artifacts of its projects on another machine. It showed only those made by the threads it lists.
- An artifact without a project, made by a thread without a project, has no row in the sidebar any more. The Artifacts page
  and its thread still show it.

## Verification Proofs
- `pnpm test` in `packages/goat2-client`: 313 files, 4179 tests passed.
- `vitest run --project unit --project unit-compiled` in `apps/web` over the artifact, host, sidebar, chat, right panel, bot
  inspector and i18n tests: 279 files, 1865 tests passed. The sidebar and artifact tests passed again after the last edit.
- `pnpm typecheck` in both packages, `pnpm lint:oxlint` and `pnpm check:ratchets`: exit 0.
- Playwright with installed Chrome, the five `e2e/artifact*.spec.ts` files, on a machine at load 37: 48 passed, 9 failed. Seven of
  the nine passed when run again one at a time. The other two, `artifacts-lifecycle.spec.ts:233` and
  `artifacts-viewer-polish.spec.ts:60` (dark), failed before this work too.

NOT RUN: a real host with the library, two real machines, a packaged app, and the browser test project.

## Open Gaps
- The Artifacts page still lists whole machines. The new page replaces that.
- `artifact_set_purpose` and `artifact_previews` have no control yet. The parity check finds their names in the demo host, so
  its pass says nothing about them.
