# GOAT Artifacts P1-D: the web and desktop surface

Status: design for lane ART-D (branch `goat2_artifacts_p1d`). Source: the Artifacts PRD (section
"P1-D") as carried by the lane brief. Builds on [P1-A](./artifacts-p1a.md) (store),
[P1-B](./artifacts-p1b.md) (tools, `subscribe_artifacts`) and [P1-C](./artifacts-p1c.md) (render
route, storage bridge, owner serving). P1-D is the last piece, so its final commit turns the store on
by default (`GOAT2_ARTIFACTS_STORE=0` turns it off).

## 1. What already existed and is reused

| Need | Reused from | What P1-D adds |
|---|---|---|
| Change feed | P1-B `subscribe_artifacts` / `artifact_updated` (metadata only, `artifacts_resync`) | the shell's artifact cache, re-listing on resync, and the same feed for another machine |
| Frame for one version | P1-C `artifact_render_open` + `/api/artifacts/render/{token}/index.html` | `ArtifactFrame.tsx`: per-mount `MessageChannel`, `frameGeneration`, port revoked on a second load, hidden preload and crossfade on a new version |
| Storage bridge | P1-C bootstrap and `POST /api/artifacts/storage/{op}` | the shell side; the bootstrap now sends a port it made with its hello (`goat.bridge.hello` + port -> `goat.storage`), so the port belongs to the frame's first document |
| Forwarding to another machine | `ui_thread_control` (`goat2-host-peer` `thread_commands.rs`), remote storage-cleanup feed (`ws/remote_storage.rs`) | an `Artifacts` command kind and a remote `subscribe_artifacts` |
| Rail, sidebar, right panel | lifted v1 `destinationRail.logic.ts`, `rightPanelStore.ts` (adapted), GOAT 2 seam `railPrefs.ts`, `ThreadSidebarList.tsx` | the `artifacts` destination, `Artifacts (N)` per project, the `artifact` panel kind |

GOAT 1 had no durable artifacts, so there is no v1 surface to match; the rail, sidebar and panel keep
GOAT 1's control order and add one item each.

## 2. Socket commands (UI connections)

All need the store (`not_available` otherwise) and capability `artifacts/1`. Each takes an optional
`machine`: the connected host clears it and forwards the frame to that machine on `ui_thread_control`
(kind `Artifacts`, peer capability `ui_thread_control.artifacts/1`, host status flag
`remoteArtifacts`); the owner runs it as a local command under `ControlThreads` and its own store.
Phones are refused for now (`phone_frame_policy`): the mobile surface is Phase 2.

| Frame | Arguments | Answer (`CommandValue`) |
|---|---|---|
| `artifact_list` | `projectId?`, `threadId?`, `kind?`, `limit?` (1..=100), `cursor?` | `artifactList {artifacts, nextCursor?}` |
| `artifact_get` | `artifactId` | `artifactDetail {artifact, versions}` (retained versions, newest first) |
| `artifact_read_text` | `artifactId`, `version?` | `artifactText {artifact, version, text}` (whole text, at most the 1 MiB cap) |
| `artifact_create` | `title`, `kind`, `text`, `projectId?`, `threadId?` | `artifactWrite {artifact, version, replayed}` |
| `artifact_promote` | `threadId`, `path`, `title?`, `kind?` | `artifactWrite` |
| `artifact_restore` | `artifactId`, `version`, `expectedVersion` | `artifactWrite` (a new latest version with the text of `version`) |

- Writes use `clientRequestId` as the store's request key (P1-A section 7) with a UI caller scope, so
  a retry after a lost answer replays (`replayed: true`) and the same key with other arguments is
  `conflict`. Every committed write publishes `artifact_updated` as the agent tools do.
- `artifact_promote` reads the file through P1-B's promote boundary for that thread (workspace,
  thread and scratch folders, no secret-like paths, 1 MiB).
- `artifact_restore` never rewrites history: version N+1 gets the text of the chosen version, change
  `restore` (an open enum value), with `expectedVersion` guarding against a concurrent write.
- `artifact_read_text` from another machine is checked against the version's `contentSha256` by the
  forwarding host before it answers (`integrity_failed` otherwise), as the render path is.
- `subscribe_artifacts` with `machine` opens the owner's feed through the connected host
  (as `subscribe_storage_cleanup` does), so the shell sees another machine's changes live.

## 3. Shell

- Rail: destination `artifacts`, shown by default when `host_status.artifacts` is true; opens
  `mode: "artifacts"` (sidebar list grouped by machine and project, the viewer in the well).
- Threads sidebar (Projects view): a collapsible `Artifacts (N)` row under each project group with the
  artifacts of its projects and of the threads it lists (any machine); a row opens the artifact in the
  active thread's right panel, or in the Artifacts destination when no thread is open.
- Right panel kind `artifact` (`artifact:<machine>:<artifactId>`): header with title and a `vN`
  picker, `Preview | Code | Diff` segment, `Restore as vN+1` on an older version.
- Preview: `html` in `ArtifactFrame`; `markdown`, `mermaid`, `chart_json` with the chat renderers;
  `svg` as an image (no script runs); `code` as a code block. Diff: the chosen version against the
  one before it (or another picked version), line by line.
- Save as artifact: one click on a live visual (`LiveVisualFrame`) and in `HtmlRenderDialog`. A live
  visual is saved as a standalone HTML document (the live-visual shell with the fragment applied as a
  final patch, plus the chart runtime when it uses one); an html.render page is read from its minted
  URL. Both go through `artifact_create`, linked to the thread and its project on the machine that runs
  the thread. `artifact_promote` serves clients that hold a workspace path.
- Bot Library: an `Artifacts` tab listing the bot conversation's artifacts.
- `ArtifactFrame.tsx` (new; `BrowserDocumentFrame.tsx` unchanged): opens a render per mount and per
  version, loads `renderUrl` in a `sandbox="allow-scripts allow-forms"` iframe, takes only the
  iframe's first hello (from its `contentWindow`, origin `null`) with the `MessageChannel` port the
  bootstrap made, so a document the artifact navigates to never reaches the bridge; closes the port on
  the iframe's second load, preloads a new version hidden and crossfades to it, and forwards
  `goat.storage` calls to `/api/artifacts/storage/{op}` with the handle and `frameGeneration`.
- Desktop: the render route as P1-C designed it (`frame-ancestors` = the exact `goat2*://app` origin);
  the shell CSP keeps `frame-ancestors 'none'` and allows the host origin in `frame-src`.

## 4. Tests (acceptance map)

| Acceptance | Test |
|---|---|
| socket commands local and forwarded, replay, restore, switch off, phone refused | `crates/goat2-host/tests/artifacts_ws.rs`, `remote_thread_view.rs` |
| rail -> list -> open -> version switch -> restore -> save from a live visual | `apps/web/e2e/artifacts.spec.ts` (fake host scene `artifacts`; the dev server's demo render route sends the real route's frame headers) |
| bridge: port only for the frame's own first document, handle and generation on every call | `apps/web/src/artifacts/ArtifactFrame.browser.test.ts` |
| feed: paging, changes during a list, resync, another machine only with `remoteArtifacts` | `apps/web/src/host/artifacts.test.ts` |
| shell `frame-ancestors 'none'`, frame loads with zero CSP violations, `https://evil.example` blocked | desktop CSP unit test, Playwright CSP check, P1-C host Chrome test |
| switch on by default, `GOAT2_ARTIFACTS_STORE=0` off | `crates/goat2-host/tests/artifacts_store_switch.rs` |


## 5. ART-UX (2026-12-08): side panel everywhere, timeline chips, steady machine list

- Every place that lists artifacts opens one in a right side panel: a thread's panel (sidebar "Artifacts (N)" rows,
  timeline chips, "Save as artifact"), or, on the Artifacts page and with no thread open, the page's own panel (the
  thread panel under the page key `goat2-artifacts-page`). The tab may name a version (`artifact` surface `version`).
- Timeline chips: a turn's artifact.create / update / promote calls become one chip per artifact after its answer
  (`turnArtifactTargets.ts`, `TurnArtifactCards.tsx`). The host keeps `outputMeta.artifact` (`CompactArtifactRef`:
  artifactId, version, kind, title) on the tool row. A visual or page saved with "Save as artifact" gets the same chip
  under it (`savedArtifacts.ts`).
- Another machine's artifact that cannot be reached (`remote_unreachable`, `not_available`, or the fleet lists the
  machine as not online) shows "<machine> is offline" with Try again (`ArtifactMachineOffline.tsx`).
- The page's machine list: every fleet machine in one order (this machine, then by name); per-machine feed holds are
  diffed, the feed reuses a machine's list object until that machine changes, and the footer counts answered/total
  machines with the Connect Hub card.
- artifact.create / promote default to the calling thread's project (host side) unless the call names one.

## 6. ART-UX (2026-12-08): the owner's hosted web views artifacts

The hosted web (`app.trygoat.ai`, signed in with the owner's account) reaches one machine at a time through the Pen
relay: `POST /v2/ws-ticket` -> `/v2/tunnel/<nodeId>` -> Noise_IK -> `GET /ws` (`hostedPenTransport.ts`). On that
machine it is a same-account verified client on the phone router.

- **Policy** (`phone_frame_policy`): `subscribe_artifacts`, `artifact_list`, `artifact_get`,
  `artifact_read_text` and `artifact_render_open` without `machine` need scope `orchestration:read`. Since #6981 the
  same reads with `machine` need an owner pairing (the owner's hosted web is one) with `orchestration:read`;
  `artifact_create` and edits of another machine's artifacts need an owner pairing with `orchestration:operate`,
  `artifact_promote` also needs `filesystem:read`, and local edits need `orchestration:operate`. A temporary web
  session never writes, and `artifact_save_to_workspace` stays local UI only. `host_status.remoteArtifacts` is false
  there.
- **Routes**: the phone router serves `/api/artifacts/render/...` and `/api/artifacts/storage/...` (behind the same
  admitted-client check), so the render a hosted shell opened is read over the same E2EE session.
- **Frame**: an iframe cannot load a URL through a JS tunnel, so the hosted web frames its own page
  `/artifact-shell.html` (served with the route's policy: `HTML_CSP`, `frame-ancestors 'self'`, `sandbox
  allow-scripts allow-forms`, `FRAME_PERMISSIONS_POLICY`), reads the render document through the Pen session
  (`HostedPenTransport.httpFetch`, origin `http://goat2.pen`), and posts it once to that page, which takes one document
  only from its parent window and writes it into itself. The storage bridge is the desktop one: the first hello with its
  port, storage calls with the handle over the same session; a later navigation closes it. No render URL or token ever
  reaches a frame's address.
- **Offline**: with no open session the panel says the machine is offline.
