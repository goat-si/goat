# Views of one artifact read that artifact

## Goal
A turn's artifact chip and the right panel's artifact tab read the one artifact they show. Opening a thread with a chip
does not list the machine's artifacts, and an artifact of any age is found.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `5bdde7f4bfc` (2026-12-25).

- Read in code: `TurnArtifactCards.tsx` and `ArtifactPanelSurface.tsx` held the machine's scope and searched its list.
  `ArtifactsFeedController.readAll` reads that list in pages of 100, one after another, up to 20 pages. One chip could
  send 20 `artifact_list` requests per machine, and an artifact past the newest 2,000 was never found.
- Observed: the new chip test on the baseline kept the turn's own title, because nothing sent `artifact_get`.

## Decisions
- (lane) `ArtifactsFeedController.useRecord(machine, artifactId, changed)` holds one artifact and `record()` answers its
  view (status, record, deleted, message). `packages/goat2-client/src/artifactRecordHolds.ts` keeps the held records of
  one machine. The controller keeps the subscription, which list and record holds share.
- (lane) Record views are not part of `ArtifactsFeed`. `feed.scopes` names only listed machines, so an unlisted machine is
  not mistaken for one with an empty list, and a loaded chip does not redraw the views that follow the feed.
- (lane) While a read is on its way, a live frame wins unless the answer has a later `updatedAtMs`. After a live deletion
  the answer is dropped. A new subscription drops the answers to earlier reads.
- (lane) A hold takes the record from the machine's list when that list is read and live. It sends no request then.
- (lane) A failed read keeps the last known record and the reason. The next hold of that artifact, or the next
  subscription, reads again.
- (lane) A `not_found` answer counts as deleted, so the panel shows its deleted state for an id the machine does not have.
- (lane) The status watch opens before a machine's scope is made. A status replayed at once no longer starts the scope twice,
  for list holds too.
- (lane) `useArtifactRecord` keeps its subscription in state, because the manual memo hook ratchet is at zero.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/artifact-library-web-records` | artifact library web records lane | `@goat2/client` | `279e14a8bd0` (2026-12-25) |
| `feat/artifact-library-web-records` | artifact library web records lane | web | `ba31b606bf2` (2026-12-25) |

## Verification Proofs
On `ba31b606bf2`:
- `pnpm test` in `packages/goat2-client`: 310 files, 4144 tests passed. The record hold tests are in `artifactsFeed.test.ts`.
  The first 12 failed before the change (`useRecord is not a function`).
- `vitest run --project unit --project unit-compiled` in `apps/web` over the artifact, chat, right panel and side chat
  tests: 101 files, 668 tests passed. `TurnArtifactCards.record.test.tsx` covers the chip and the panel.
- `pnpm typecheck` in both packages, `pnpm lint:oxlint`, `pnpm check:ratchets`, `pnpm check:parity` and
  `pnpm check:frontend`: exit 0.

Review on `3b3c0d29e88`: the five `apps/web/e2e/artifact*.spec.ts` files with the installed Chrome: 55 passed, 2 failed. The PNG
export of a diagram (`artifacts-lifecycle.spec.ts:233`) and the dark rail tooltip (`artifacts-viewer-polish.spec.ts:60`,
which expects a non-Mac shortcut) fail the same way on the baseline `5bdde7f4bfc`.

NOT RUN: the browser test project (its Chromium build was not installed), a real host, a packaged app.

## Open Gaps
- The thread sidebar's "Artifacts (N)" rows (`ThreadSidebarList.tsx`, `useSidebarArtifactFeed`) still list every machine a
  listed thread runs on. With that sidebar mounted the machine is listed anyway. The rows need counts per project from the
  host before they can stop.
- Closed 2026-12-25: `MarkdownArtifactLink.tsx` reads its artifact with record holds too. A link that names no machine sends one
  `artifact_get` to the machine its thread runs on and one to this machine, and shows the first one's where both have it. A
  link that names another machine still asks it nothing until the person clicks.
- The panel's viewer also sends its own `artifact_get` for the versions, so opening the panel sends two.
- Every chip of a different artifact sends its own read. A resync or a reconnect repeats one read per held artifact.
