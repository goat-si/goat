# P3-M proposals: phone browser frames (lane C) and stream route (P3-B)

Thread mcp:c1c12f95-ddf5-4b3b-8414-3ab71331763a, 2026-11-30. Owner decision (relayed by lane G): follow GOAT 1.
The phone shows the **server-browser tabs** from P3-B's `apps/browser-helper`, as v1's phone showed v1
`ServerBrowser*` tabs (mobile `state/preview.ts:129-137` keeps `runtime === "server"`). Showing the desktop's own
built-in tabs through `SharedScreencast.ts` (PRD engines.md section 7) is a **deliberate later slice**, not a gap.

Both proposals port v1 shapes so the lifted mobile views (`apps/mobile/src/features/browser/*`, byte-identical to
v1 @916b5ccc) need only a new data source under `apps/mobile/src/state/preview.ts`. All v1 refs are at 916b5ccc1b2.

## 1. Host tab-list frames (lane C contract, host side P3-B)

v1: `preview.list {threadId}` -> `PreviewListResult {sessions, serverEpoch, revision}` plus the `preview.events`
stream of `opened | navigated | resized | failed | closed` with the same `(serverEpoch, revision)`
(`packages/contracts/src/preview.ts:151-170,250-317`). The client replays newer events on each list and refetches
when the epoch changes (mobile `state/preview.ts:39-117`).

Proposal, modelled on `agent_cursor` (30_wire.md): ephemeral frames on `subscribe_thread` connections, never in
`goat.jsonl` or the card.

| Frame | Fields | When |
|---|---|---|
| `browser_tabs_reset` | `threadId, epoch, revision, tabs: BrowserTab[]` | after `thread_caught_up`, and whenever `epoch` changes (helper restarted) |
| `browser_tab_changed` | `threadId, epoch, revision, change: "opened"\|"navigated"\|"resized"\|"failed"\|"closed", tabId, tab?` | each change; `tab` absent only for `closed` |

- `revision` is monotonic per `epoch`; a client drops a change with `revision <=` its own and treats a new
  `epoch` as a reset (v1 `state/preview.ts:41,99-104`). One reset per subscription removes v1's list/event race.
- `BrowserTab` = v1 `PreviewSessionSnapshot` subset the phone reads: `tabId` (<=128), `navStatus` (tagged
  `Idle | Loading{url,title} | Success{url,title} | LoadFailed{url,title,code,description,download?{id,fileName}}`),
  `canGoBack`, `canGoForward`, `viewport?`, `zoomFactor?`, `runtime: "server" | "desktop"`,
  `automationOwner?`, `updatedAt`. `failed` carries the new `LoadFailed` in `tab` instead of v1's flat fields.
- URLs and titles: P3-B (2026-11-30) proposes no scrub on these person-facing frames (v1 parity: the phone showed
  full URLs, and scrubbing query values breaks the address row and navigation), on two conditions: the frames are
  never written to logs or `goat.jsonl`, and the agent-facing paths (observe/logs, scrubbed and masked) stay
  separate. P3-V owns the final call under the PRD secrets rule (part3/lanes.md:41); asked.
- Not needed by the phone and left out: `colorScheme`, `profileId`, `reveal*`, `serverRendered` (always true
  for `runtime: "server"`).
- Desktop tabs can later use the same frames with `runtime: "desktop"` (the later slice above); this also gives the
  web client the host tab list that `docs/structure/00_map.md:47` waits for.

## 2. Stream + input route (P3-B, host relay reviewed by lane E)

v1: `GET /api/preview-stream/ws?threadId&tabId&maxWidth&maxHeight&quality` upgraded to a WebSocket
(`apps/server/src/preview/ServerBrowserStream.ts:61-100`; defaults maxWidth 1280 (max 7680), maxHeight 800
(max 4320), quality 70); input from `ServerBrowserViewerInput.ts`, output from `ServerBrowserViewerOutput.ts`;
client `packages/client-runtime/src/preview/serverBrowserStream.ts` and the mobile WebView script
`preview-stream.browser.ts`.

Proposal: the same route and message set, served by the host on the phone's `goat2` service line (M-A
`pen/mobile` `Dial`), the host relaying to browser-helper's viewer attach. No hub ticket: the dialed service
stream is already authenticated, so v1's `resolveDeviceHubAccess` step goes away (mobile `state/preview.ts:183-218`).

- Server -> viewer: **binary** JPEG frames; JSON `{type, ...}` for `viewport`, `control`, `clipboard`,
  `download`, `fileChooser`, `fileChooserClosed`, `popup`, `pointer`, `cursor-state`, `probe`
  (`ServerBrowserStream.ts:146-172`). `control` = v1 `PreviewStreamControl` {`canOperate`,
  `controller: agent|you|another-viewer|unclaimed`, `generation`, `private?`, `waitingForPerson?`,
  `handBackNotice?`, `dialog`}: this is what the M2 band shows ("Agent has control", Take over, hand back).
  Close codes: tab gone, 1012 reconnect, 4503 + `PreviewStreamHostSetup` JSON (`preview.ts:143-149`).
- Viewer -> server: `ack`, `mouse`, `wheel`, `key`, `text`, `resize`, `takeControl`, `releaseControl`,
  `navigate`, `reload`, `stopLoading`, `dialog`, `clipboard`, `probe`.
- Flow control as v1: one frame in flight until the viewer's `ack`, only the newest frame waits, a viewer whose
  socket buffer overflows is dropped (`ServerBrowserStream.ts:129-160`). PRD budget: 15 fps default, frames only
  while a viewer is attached (browser.md perf row).
- `private`: while a secret field has focus, viewers other than the controller get no frames (v1 control doc).
- `/upload` and `/download` (`ServerBrowserStream.ts:61-66`): uploads show "Do this on the Mac" on the phone
  (PRD); downloads in a later slice.
- Agent Stop is not on this socket: it is the thread's interrupt command (already on the wire).

## Asks

Status 2026-11-30: P3-B agrees with sections 1 and 2 as written; browser-helper (lift of v1 `ServerBrowser*`)
starts after its I4 slice, with viewer attach + tab events as its first slices (branch `goat2_browser`).

## Settled 2026-11-30 (lane C, P3-B, P3-V)

- **Contract (lane C C5-26):** `HostFrame::BrowserTabsReset {threadId, epoch, revision, tabs}` and
  `HostFrame::BrowserTabChanged {threadId, epoch, revision, change, tabId, tab?}`, wire-only like `agent_cursor`.
  `epoch` 1..=128 chars; `revision` u64, a reset may be 0, a change is >= 1, monotonic per epoch; `change` is an
  open enum (a client ignores unknown values); `tab` absent only for `closed`. `BrowserTab` keeps v1's
  `navStatus._tag` so the lifted views read it unchanged; bounds url 2048, title 512, description 1024, download
  id 128 / fileName 255; `runtime` is **required** (open enum `server | desktop`); `updatedAt` RFC 3339; at most
  64 tabs per thread (`BROWSER_TABS_MAX`, equal to the helper's cap). Delivery: only on `subscribe_thread` for
  that thread, from a host with the browser surface; the first browser frame is a reset right after
  `thread_caught_up` (`tabs: []` when none); a new epoch, resume or overflow catch-up gets a fresh reset; no reset
  means no tabs.
- **Producer (P3-B):** browser-helper emits them with epoch = helper process epoch; stream route built with lane E
  behind `phone_may`; `navigate` and `takeControl` act with the person's authority.
- **Secrets: deliberate difference (P3-V ruling, thread mcp:06b858fe-38ed-4b06-aeb3-01faa598410d).** These
  person-facing frames carry full URLs, titles and descriptions unscrubbed (v1 parity) on five required conditions.
  (1) Never persisted: not in goat.jsonl, card caches, checkpoints, host logs, tracing spans, crash or diagnostic
  reports, or any host disk cache. The phone keeps them in memory only, with no notification or lock-screen text
  built from them. (2) Sent only to the owner's UI and paired devices over the authenticated channel, never to an
  agent, model, MCP result, relay log or non-controller viewer. (3) Agent-facing paths stay separate and go
  through `packages/secret-redaction`. (4) URL userinfo (`user:password@`) is stripped before a frame leaves the
  helper. (5) Picture frames keep v1's `private` rule plus P3-B's capture-time redaction.
  For P3-M this means the mobile `preview` source holds tabs in memory only (no `mobile-database` rows, no
  shell-cache entry), and push or Live Activity text never reads them.

- Lane C: the two frames and `BrowserTab` in `goat2-contracts` (ts-rs into `packages/contracts-rs`).
- P3-B: browser-helper viewer attach with the v1 message set, tab change events with `(epoch, revision)`, and the
  host relay route; tell P3-M the branch so the mobile source can be built against it.
- M-A / M-B: `Dial` stream and codec; P3-M plugs `state/preview.ts` into them and touches nothing else shared.
