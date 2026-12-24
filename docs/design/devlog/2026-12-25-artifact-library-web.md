# Artifact library on web: pages, counts, the project rows and the page

## Goal
Web and desktop read the artifact library of [artifacts-library.md](../artifacts-library.md) page by page, the thread
sidebar's "Artifacts (N)" rows stop reading whole machines, and the Artifacts page browses 100,000 artifacts.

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
- The page asks each machine for 40 artifacts at a time, or 12 with more than four machines, and shows one ordered list. While
  a machine may still hold an earlier artifact than the ones after its last loaded one, those later ones wait.
- The list draws only what is on screen. What arrives above while the person is further down waits behind a button, so
  nothing on screen moves.
- Cards show the host's preview text. Previews are asked for in groups, 90 ms after the first new card appears.
- Browsing, the sidebar holds the choices. With an artifact open it holds the same list, and going back ends at the same place.
- A selection stays through a search and a filter, with its count shown, and ends with the view.
- A project the page cannot name is not offered as a choice.

## Changed behaviour
- Rows are ordered by the last change, as the library is. They were ordered by creation.
- A group shows all artifacts of its projects on another machine. It showed only those made by the threads it lists.
- An artifact without a project, made by a thread without a project, has no row in the sidebar any more. The Artifacts page
  and its thread still show it.

## Verification Proofs
On the merge of the host branch at `07d44806cd6` and `goat2` at `bd6059e1644`:

- `pnpm test` in `packages/goat2-client`: 314 files, 4196 tests passed.
- `vitest run --project unit --project unit-compiled` in `apps/web` over the artifact, host, sidebar, chat, right panel, bot
  inspector and i18n tests: 1918 tests passed, 1 failed (`failedMarks.test.tsx`, see Open Gaps).
- `pnpm typecheck` in both packages, `pnpm lint:oxlint`, `check:ratchets`, `check:parity` and `check:frontend`: exit 0.
- `e2e/artifacts-library.real.spec.ts` against a real `goat2-host` with 130 artifacts: every page once in the host's title order,
  no `artifact_list`, live change, search, purpose, opened, archive and undo, previews. Passed.
- Playwright with installed Chrome, all `e2e/artifact*.spec.ts` files: 56 passed, 2 failed. The two,
  `artifacts-lifecycle.spec.ts` (diagram to PNG) and `artifacts-viewer-polish.spec.ts` (rail tooltip, dark), failed before this
  work too.
- `artifacts-library.spec.ts` on the demo host: 100,000 artifacts, at most 60 drawn.

NOT RUN: 100,000 artifacts in a real host behind the page, two real machines, a packaged app, the browser test project.

## Open Gaps
- Search covers titles. The host can search contents (`in: content`), but the page has no control for it.
- The page does not warn when a host nears its storage limit: no answer carries the usage. `artifactStorageLimitGiB` has no
  control in the web settings.
- The chosen view and filters are kept while the app runs. They are not in the address.
- A machine whose counts fail while its pages arrive is missing from the counts without a note.
- `failedMarks.test.tsx` ("matches the summary the host's start_failed_hold writes") fails on `goat2` at `82df2afbc60` too: the
  text it looks for moved in the Rust source.
