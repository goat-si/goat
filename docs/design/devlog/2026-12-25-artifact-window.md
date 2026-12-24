# Artifact windows, and the bot Library's artifacts by thread

## Goal
A view of one thread's artifacts reads that thread's artifacts, page by page, and stays current. The bot Library lists and
searches all of its conversation's artifacts, however many artifacts the machine has.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `f11179d7b3f` (2026-12-25), which has the record holds of
[2026-12-25-artifact-record-holds.md](./2026-12-25-artifact-record-holds.md).

- Read in code: `BotLibrary.tsx` listed the whole machine, up to 20 `artifact_list` requests of 100, and filtered the
  result by thread in memory. A thread's artifact past the machine's newest 2,000 was missing.
- Read in code: `artifact_list` takes a `threadId` and orders by `createdAtMs`, then id, newest first
  (`crates/goat2-host-store/src/artifacts/helpers.rs`, `list_sql`). Its cursor names the last artifact of a page. It gives
  no total.
- Read in code: the Library has no way to load older content. "Show {count} more" opens rows that are already in memory.

## Decisions
- (lane) `packages/goat2-client/src/artifactWindow.ts` holds the windows of one machine. `ArtifactsFeedController` keeps the
  subscription, which list holds, record holds and windows share.
- (lane) An `ArtifactPageSource` owns the page request, the reading of its answer, the filter match and the order. The
  only source is `threadArtifactSource(threadId)`. Views of one machine whose sources have the same key share a window.
- (lane) A window reads one page when it opens and one per `loadMore`. It has no mode that reads everything.
- (coordinator) The Library asks for the rest itself, in a small hook in `BotLibrary.tsx`. Rows show as each page arrives. A
  failed page stops it. It starts again on "Try again", with the next subscription or when the view is opened again.
- (review) The Library says when a page failed, below the rows it has, with "Try again". It says that nothing matches a search
  only when every page is there. Both use texts the artifact list already had.
- (review) `loadMore` subscribes again where the machine had refused the subscription, so "Try again" works there too. Without
  a connection it does nothing, because the next connection starts over.
- (lane) The loaded range ends at the last record of the last page as that page had it, also when that record is deleted
  later. A new record past the range is left for its page.
- (lane) A loaded record whose place moves past the range stays loaded at its new place. The order of
  `artifact_list` never moves a record, so only a later source can reach this case.
- (lane) The view says when any page is being read, the first one after a resync included. The Library needs this to go on
  when that page reads the same as before.
- (review) A later page that names itself as the next one ends the window. The Library asks for pages by itself, so a machine that
  repeats a cursor would otherwise be asked forever. The first page read again may name the same next page as before.
- (lane) `threadArtifacts` in `artifactGroups.ts` lost its last user and was removed, as the unwired seams check asks.

## Cost
Opening the Library costs one request per 100 artifacts of that thread, in sequence. A thread with 1,000 artifacts takes 10
requests, one after another. A resync or a reconnect starts that sequence again.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/artifact-library-window` | artifact library window lane | `@goat2/client` | `5bd4d5612b5` (2026-12-25) |
| `feat/artifact-library-window` | artifact library window lane | web | `02c1b251e6c` (2026-12-25) |

## Verification Proofs
On `02c1b251e6c`, unless a line says otherwise:
- `pnpm test` in `packages/goat2-client`: 312 files, 4167 tests passed, run on the same client code before the commit. The
  window's tests are in `artifactWindow.test.ts`.
- `vitest run --project unit --project unit-compiled` in `apps/web` over the artifact, host, chat, bot inspector, bot home,
  right panel and sidebar tests: 321 files, 2206 tests passed.
- `BotLibrary.artifacts.test.tsx`: three pages in order with one request at a time, all rows listed and searchable. A failed
  second page. A resync. A thread switch and an unmount between pages. All three tests failed on the baseline.
- `pnpm typecheck` in both packages, `pnpm lint:oxlint`, `pnpm check:ratchets`, `pnpm check:parity` and
  `pnpm check:frontend`: exit 0.
- Playwright with the installed Chrome, on the same code before the commit: the five `e2e/artifact*.spec.ts` files,
  `bot-home-narrow.spec.ts` and `session-clear-bot-reset.spec.ts`. 64 passed, 2 failed:
  `artifacts-lifecycle.spec.ts:233` and `artifacts-viewer-polish.spec.ts:60` (dark). Both were reported by the
  coordinator as failing on the base. This lane did not run them there.

Review, on the commits after `62de9d3da3d`:
- Five new tests, each seen failing before its change: a repeated cursor, `loadMore` after a refused subscription, a search while
  pages are coming, a failed later page and a failed first page.
- `pnpm test` in `packages/goat2-client`: 312 files, 4169 tests passed.
- `vitest run --project unit --project unit-compiled` in `apps/web` over the artifact, host, chat, bot inspector, bot home, right
  panel and sidebar tests: 321 files, 2209 tests passed.
- `pnpm typecheck` in both packages, `pnpm lint:oxlint`, `pnpm check:ratchets`, `pnpm check:parity` and
  `pnpm check:frontend`: exit 0.
- Playwright with the installed Chrome, the same seven spec files as above: 64 passed, and the same 2 failed.
- Temporary Playwright runs on the demo host, light and dark, with 250 artifacts in the bot's thread: every `artifact_list` has
  the thread's id, all 250 rows show, and the search finds the oldest one. With a failing second page, 100 rows and the
  error show, and "Try again" reads the rest. The development build reads the first page twice. Without React's strict mode
  it reads it once.

NOT RUN: a real host, a packaged app, and the browser test project. No committed spec opens the Library's Artifacts tab.

## Open Gaps
- `ArtifactsMode.tsx`, the thread sidebar (`ThreadSidebarList.tsx`, `SidebarProjectArtifacts.tsx`) and
  `MarkdownArtifactLink.tsx` still list whole machines, with the 2,000 limit.
- After a resync the window has only its first page again, so a long Library list gets shorter until the next pages arrive.
- The unjustified React effect ratchet is at its limit (126 of 126) with the Library's new effect.
