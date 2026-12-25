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
- The page asks this machine for 40 artifacts at a time and any other for 20, and shows one ordered list. While a machine may
  still hold an earlier artifact than the ones after the end of its loaded range, those later ones wait.
- After a reconnect or a resync a window reads back to where it was, at most 25 pages. Its old rows stay until the page that
  covers them has arrived. When a machine joins or leaves, the others keep their pages.
- A machine is asked for at most four counts at once, and again after 500 ms when it was busy. Changes start a new round of
  counts only after the one on its way.
- A machine that answers `remote_outdated` is remembered as such until a reconnect, a resync or a retry, so every control that
  needs the library knows it.
- A search can look in contents (`in: content`). Only the host has the texts: a listed artifact stays while the other filters
  fit, and one made or changed since appears with the next search. A machine without the library is named and left out,
  because its title matches would pass for content matches.
- The list draws only what is on screen. What arrives above while the person is further down waits behind a button, and so
  does a loaded artifact that moves up from the screen or below it.
- Which projects there are comes from counts without a filter, so a filter cannot turn one project into another of the same
  title. That is one more count for each machine while a filter is on.
- Cards show the host's preview text. Previews are asked for in groups, 90 ms after the first new card appears.
- Browsing, the sidebar holds the choices. With an artifact open it holds the same list, and going back ends at the same place.
- A selection stays through a search and a filter, with its count shown, and ends with the view. A bulk delete takes the
  versions of the moment the question is asked.
- A project the page cannot name is not offered as a choice.

## Changed behaviour
- Rows are ordered by the last change, as the library is. They were ordered by creation.
- A group shows all artifacts of its projects on another machine. It showed only those made by the threads it lists.
- An artifact without a project, made by a thread without a project, has no row in the sidebar any more. The Artifacts page
  and its thread still show it.

## Verification Proofs
On the merge of the host branch at `0ea8041d583` and `goat2` at `aa43d2b51b5`, `e97534ec219`:

- `pnpm lint:oxlint`, `check:ratchets` (`device-action-and-frame-parity` 0 / 0, `rust-file-lines-over-1000` 118 / 118),
  `check:parity` (0 findings), `check:frontend`, `check:entry-bundle` and `pnpm -r typecheck`: exit 0.
- `pnpm test` in `packages/goat2-client`: 315 files, 4210 tests passed.
- `vitest run --project unit --project unit-compiled` in `apps/web` over the artifact, host, sidebar, chat, right panel, bot
  inspector and i18n tests: 1942 tests passed, 1 failed (`failedMarks.test.tsx`, see Open Gaps).
- `cargo fmt --all --check` and `cargo check --workspace --all-targets --locked`: exit 0.
- On the merge before the last `goat2` commit, `c538c9dbb5c`: `cargo test` of `goat2-contracts`, the artifact tests of
  `goat2-host-store`, the setting tests of `goat2-host-ports` and `goat2-host-mcp-dispatch`, and `artifacts_ws`,
  `artifacts_mcp`, `host_json_contract` and `remote_thread_view` of `goat2-host` passed.
- Playwright with installed Chrome, all `e2e/artifact*.spec.ts` files, on a machine at load 107: 56 passed, 4 failed. Two passed
  when run again, `artifacts-library.real.spec.ts` and one of `artifacts.spec.ts`. The other two, `artifacts-lifecycle.spec.ts`
  (diagram to PNG) and `artifacts-viewer-polish.spec.ts` (rail tooltip, dark), failed before this work too.
- `e2e/artifacts-library.real.spec.ts` runs a real `goat2-host` with 130 artifacts: every page once in the host's title order, no
  `artifact_list`, live change, title and content search, purpose, opened, archive and undo, previews.
- `artifacts-library.spec.ts` on the demo host: 100,000 artifacts, at most 60 drawn.
- Independent review, three rounds: 2 P1 and 9 P2 at `7d23c23f559`, 4 P2 at `4523676a6d6`, 2 P2 at `4aaee7fedbf`. All were
  changed. The changes after the third round have tests and no further review.

`worktree_threads` and `remote_thread_view` fail in a shell that has `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST=0`, as a shell started by
an agent can: the tests expect the approval that this variable turns off.

NOT RUN: 100,000 artifacts in a real host behind the page, two real machines, a packaged app, the browser test project.

## Open Gaps
- A project outside a machine's 50 largest cannot be chosen there, and a choice made elsewhere leaves that machine out.
- A machine that joins while the person is far down shortens the list until its pages have caught up.
- The page does not warn when a host nears its storage limit: no answer carries the usage. `artifactStorageLimitGiB` has no
  control in the web settings.
- The chosen view and filters are kept while the app runs. They are not in the address.
- A machine whose counts fail while its pages arrive is missing from the counts without a note.
- `failedMarks.test.tsx` ("matches the summary the host's start_failed_hold writes") fails on `goat2` at `82df2afbc60` too: the
  text it looks for moved in the Rust source.
