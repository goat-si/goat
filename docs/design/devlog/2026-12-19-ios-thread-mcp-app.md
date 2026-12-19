# iOS thread feed: MCP apps (ThreadMcpApp)

Lane S7, branch `goat2_nt_ios_s7_mcp_app`. Class C4: a new client contract, and untrusted HTML that can ask the host to run tools,
send messages, open links and save files. Status: PLAN round 3 (rounds 1 and 2: FAIL; see the amendments at the end, which win over the sections above).

## RN behavior to match

- Inline: `thread-feed/renderFeedEntry.tsx:211-224` renders `ThreadMcpApp` (`features/threads/McpAppWebView.tsx:202-789`).
  Fullscreen: route `ThreadMcpApp` (`Stack.tsx:963-969`, `McpAppFullscreenScreen.tsx`).
- Host protocol `2026-01-26` (`client-runtime/src/mcpApps/host.ts`): requests `ui/initialize`, `ping`, `tools/call`,
  `resources/read`, `ui/open-link`, `ui/message`, `ui/request-display-mode`, `ui/update-model-context`, `ui/download-file`
  (`:222-375`); notifications `initialized`, `size-changed`, `request-teardown` (`:377-400`); host-sent `tool-input` once and
  `tool-result` when it lands (late results without repeating the input), `host-context-changed`, `ui/resource-teardown` with a reply
  or a 2 s timeout (`:411-483`). Limits: 256 KiB per message, 16 requests in flight, JSON-RPC validation and error codes
  (`:7-9,149-220`); tool results normalized (`:154-170`); display modes are the host's intersected with the app's declared ones
  (`:224-253,311-330`); downloads from embedded resources or resource links (`:492-539`).

## Contract (exactly what the Rust FFI owners bind)

GOAT 2 sends the four app requests as one `mcp_app_request` frame and answers through `command_result`
(`crates/goat2-contracts/src/mcp_app.rs:1-126`, `subscribe/client_frame_providers_bots.rs:1111-1130`); an asset URL is minted with
`create_asset_url` (`:762-785`). A separate protocol, so a client that does not bind it cannot claim the feature:

```swift
public protocol GoatCoreMcpAppClient: Sendable {
    /// mcp_app_request { threadId, itemId, request } -> command_result value.
    /// callTool -> mcpCallTool, toolInfo -> mcpToolInfo, readResource -> mcpReadResource, updateModelContext -> empty Data.
    /// A refusal throws GoatCoreError.mcpAppRefused(reason:) with McpAppRequestErrorReason's wire value
    /// (not-an-app, provider-unsupported, session-stopped, tool-not-callable, unsupported-content, request-failed);
    /// remote_outdated throws GoatCoreError.remoteOutdated.
    func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data
    /// create_asset_url { threadId, attachmentId } -> absolute URL (host base + relativeUrl) and expiresAt.
    func mcpAppAssetURL(threadID: String, machineID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL
    /// The producing item (type dynamic_tool): its input and output.result as JSON; nil fields while still running.
    func mcpAppToolCall(threadID: String, machineID: String?, itemID: String) async throws -> GoatMcpAppToolCall
}
public struct GoatMcpAppTarget { threadID (source thread), itemID, machineID? }
public enum GoatMcpAppRequest {
    case callTool(name: String, arguments: Data)            // JSON object
    case toolInfo(name: String)
    case readResource(uri: String)
    case updateModelContext(conversationThreadID: String, content: Data?, structuredContent: Data?) // nil = absent; both nil clears
}
public struct GoatMcpAppAssetURL { url: URL; expiresAt: Date }
public struct GoatMcpAppToolCall { arguments: Data?; result: Data? }
```

JSON null and absent stay apart (`Data?` absent, `"null"` present). The feed item gains `GoatMcpAppReference` (attachmentID, server,
tool, resourceURI, csp: connect/resource/frame/baseUri domains, permissions: camera, microphone, geolocation, clipboardWrite,
prefersBorder; RN `goat2-client shared/mcpApp.ts:34-55,110-140`) beside the existing fields, defaulting to nil. The feed draws an app only
when the reference is present and the client is a `GoatCoreMcpAppClient`; otherwise nothing (as today). Asset URL: minted once per
document; a reload or the restart mints again (RN keeps the first URL, `McpAppWebView.tsx:286-300`).

## Trust boundary

- A trusted outer document (loaded with `loadHTMLString`) holds the app in `<iframe sandbox="allow-scripts allow-forms" allow="...">`,
  ported from RN `outerDocument` (`McpAppWebView.tsx:146-161`): it forwards only messages whose `event.source` is that frame, wraps
  them with a per-document secret and `active = navigator.userActivation.isActive && document.activeElement === frame`, and reports a
  second frame load as navigated away. Its relay runs in an isolated content world; the native handler drops anything without the
  secret or from an older document (a generation number per document). Responses (no `method`) are forwarded too.
- Navigation (port of `shouldAllowMcpAppNavigation`, `:120-143`): the outer document, `about:blank`, the exact minted app URL and
  CSP-declared `https` frame domains for subframes; everything else is cancelled, never opened outside. No popups, no downloads by
  navigation, non-persistent data store, no file access. The existing trusted-click and external-open paths are off in this mode; a link
  leaves only through `ui/open-link` and its confirmation. The zero-egress lockdown of `live-html` does not apply; the app's network
  follows the CSP the host serves with the HTML (RN `injectMcpAppCsp`), and camera or microphone requests are denied unless the app
  declared them (`WKUIDelegate` media capture).
- Fullscreen needs `active` from the outer relay; without it the host answers with the current mode.

## Gates and races (RN `McpAppWebView.tsx:487-640`, `McpAppFullscreenScreen.tsx:20-162`)

- `tools/call`: `toolInfo` first; not callable: refused; not read-only: "Allow <server> to run <title or name>?" with the arguments
  as pretty JSON, action "Allow".
- `ui/open-link`: http(s) only, allowed by the app link policy, "Open a link from <server>?" with the URL, action "Open".
- `ui/message`: user-role text only; binds the conversation and the document's host before asking "Send this message from
  <server>?" (action "Send"), checks both again after, then queues on the conversation's outbox.
- `ui/download-file`: "Save a file from <server>?" with the file names, action "Save"; embedded bytes or a read resource, names
  sanitized, 25 MiB cap, share sheet; a failed share is reported.
- Dismissing any dialog declines (`McpAppHostRefusal`).
- `ui/request-display-mode` fullscreen: only with `active`, not while the conversation waits on an approval or a question, only while
  the thread screen is focused; after the app's teardown these are checked again (and the document is still current), else the app
  reloads inline. The fullscreen route carries the thread and item only; the screen resolves the app from the stored producing item and
  uses the route's thread as the conversation, so a link cannot supply an app or a target. An approval or a question arriving while
  fullscreen closes it.

## Lifecycle

Inline height from `size-changed`, clamped 80 to 420 and cached per item and attachment (`mcpAppSizing.ts:3-7`); one automatic
restart after the web content process ends, then an error with Reload; navigated away: a placeholder with Reload; at most a few live
app web views (RN's widget slots); the inline view shows a placeholder while its app is fullscreen. Host context: theme and style
variables, dimensions, safe-area insets in fullscreen, locale, time zone, platform mobile, touch, tool info; resent when one of them
changes.

## Files (each under 600 lines)

`Protocols/GoatCoreMcpAppClient.swift` (protocol and models), `Features/Thread/McpApp/`: `ThreadMcpAppHost.swift` and
`ThreadMcpAppHost+Requests.swift` (protocol), `ThreadMcpAppDocument.swift` (outer document, navigation policy, relay),
`ThreadMcpAppView.swift` (inline), `ThreadMcpAppGates.swift` (confirmations, downloads), `ThreadMcpAppScreen.swift`
(fullscreen); the demo app in `Protocols/PreviewGoatCoreClient+McpApp.swift`. The route registration call goes in
`GoatAppDestinations.swift` (shell's file; named as a hook).

## Order and checks

1. Contract and models, with encoding tests for every request, null versus absent, and the refusal reasons.
2. Host, red-first from `host.test.ts` plus: message over 256 KiB, a 17th request, unknown method, invalid params, display-mode
   intersection, late tool result, teardown reply and timeout.
3. Document and relay, red-first: a forged envelope, a message from a nested frame, a stale document, a response, timer-driven
   fullscreen without `active`, navigation to an undeclared domain, a popup.
4. Gates, red-first: refused tool, read-only tool without a prompt, declined and allowed tool, link, message (and conversation change
   while the dialog is open), download over the cap, fullscreen while awaiting the user and after focus loss.
5. UI and route, demo app, headless renders (inline app, a confirmation), then a simulator pass of the demo app on the shared iPhone
   simulator through Phone Use: confirmations, fullscreen in and out, a forged message from the demo page. A paired live client pass
   waits for the FFI binding (NOT RUN until then).

## Round 3 amendments (round 2 audit: FAIL, four P1)

**Split.** This PR ships the inline app only: `availableDisplayModes` is `["inline"]`, so `ui/request-display-mode` always answers
`inline` and no fullscreen path exists. Fullscreen comes in its own PR: it needs the route to carry the validated pair of producing
thread and conversation thread (RN keeps them apart, `McpAppFullscreenScreen.tsx:26-58`), so it starts with a route change agreed with
the shell lane. The sections above on fullscreen apply to that PR, not this one.

**CSP and egress.** The GOAT 2 asset server serves every HTML asset with its fixed `HTML_CSP` (`goat2-host-assets`: `connect-src blob:
data:`, `frame-src 'none'`), remote machines included; RN's `injectMcpAppCsp` does not apply. Native follows the host: the
navigation policy allows the outer document, `about:blank` and the exact minted app URL only; declared frame domains are not opened (the
CSP forbids frames anyway); `hostCapabilities.sandbox` still reports what the app declared, as RN does. Camera, microphone and
geolocation are denied (`WKUIDelegate` media capture returns deny).

**Contract, exact.** `GoatCoreMcpAppClient` stays a separate protocol; `CutoverGatedGoatCoreClient` does not conform, so nothing
claims the feature until the FFI owners bind it (and forward it through that wrapper).

```swift
public struct GoatMcpAppTarget: Sendable, Equatable { let threadID: String; let itemID: String; let environmentID: String? }   // the connection to send on, never serialized
public enum GoatMcpAppRequest: Sendable, Equatable {
    case callTool(name: String, arguments: Data)    // JSON object
    case toolInfo(name: String)
    case readResource(uri: String)
    case updateModelContext(conversationThreadID: String, content: Data?, structuredContent: Data?) // nil = field absent
}
func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data
func mcpAppAssetURL(threadID: String, environmentID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL
func mcpAppToolCall(threadID: String, environmentID: String?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall
```

Wire (client frames, `subscribe/client_frame_providers_bots.rs`):
- No frame carries `machine` (independent review P1-3): a paired phone reaches each machine over that machine's own connection,
  and the host refuses `machine` on `mcp_app_request` from a phone (`crates/goat2-host-ws/src/ws/phone_policy.rs:132-140`, LocalUiOnly).
  `environmentID` picks the live client's socket for that machine. `GoatMcpAppWire` (`Sources/Protocols/GoatMcpAppWire.swift`)
  builds the exact parameters for `performCanonicalRPC`; `GoatMcpAppWireTests` pins them.
- `{"type":"mcp_app_request","reqId","clientRequestId","threadId","itemId","request":{"op":"call_tool","name","arguments"}}`;
  the other ops are `tool_info {name}`, `read_resource {uri}`, `update_model_context {conversationThreadId, content?, structuredContent?}`
  (`mcp_app.rs:17-45`, `deny_unknown_fields`). Answer `command_result`: `mcpCallTool`, `mcpToolInfo`, `mcpReadResource`, or ok;
  `error.reason` one of `McpAppRequestErrorReason` (`mcp_app.rs:86-96`) mapped to `GoatCoreError.mcpAppRefused(reason:)`; an older
  remote machine answers `remote_outdated`.
- `{"type":"create_asset_url","reqId","clientRequestId","threadId","attachmentId"}` -> `assetUrl {relativeUrl, expiresAt}`
  (`:762-785`, `mcp_app.rs:108-125`); the client joins `relativeUrl` to the host it is connected to.
- The producing call: the existing `get_turn_item {threadId, itemId, runId?}` (`:729`) returns the bounded item; the client reads its
  `input` and `output.result` (nil while it runs). Absent fields stay absent; the contract has no JSON null for them.

**Late results.** The inline view asks for the producing call when the host is created and again whenever the feed's entry for that
item changes (its lifecycle or revision), and hands each answer to `setToolCall`, which sends the input once and the result once
(`host.ts:436-447`, RN subscribes to the item the same way, `McpAppWebView.tsx:416-428`).

**Activation.** `active` comes from the outer relay only. In this PR no request depends on it (no fullscreen); links, messages,
downloads and non-read-only tools always ask, so a missing `navigator.userActivation` fails closed. The simulator pass checks the relay
with a forged message from the demo page.

## Round 4 notes (round 3 audit: FAIL, three P1; the audit cap is reached, so these go to the code review)

- **Late results.** The feed's MCP app item carries a `GoatMcpAppReference` with `sourceThreadID` (RN `entry.sourceThreadId`),
  `itemID`, `runID?` and `itemRevision?` beside the RN reference fields. The inline view reads the producing call
  (`get_turn_item {type, reqId, clientRequestId, threadId, itemId, runId?}`, `client_frame_providers_bots.rs:729-760`) when its
  host is created and again whenever the item's `itemRevision` changes; with no revision it reads again on every feed update of
  that item until a result arrives. An absent, explicit-null, bounded or unavailable output gives no result; the app still runs.
- **Destinations.** Inline, both threads come from the feed, as RN passes them (`renderFeedEntry.tsx:211-224`): app requests and the
  producing call target the source thread; `ui/message` and `ui/update-model-context` target the conversation, the thread whose feed
  shows the app. Nothing comes from a route or the app. A message binds the conversation and the host before its confirmation and
  checks both after (`McpAppWebView.tsx:542-565`). Fullscreen, with its lineage check, stays in the later PR.
- **Teardown.** Overlapping teardowns share one request (fixed in `6c0f4076dda`, test `testOverlappingTeardownsShareOneRequest`).

## Contract implementation (partial)

- `apps/mobile-ios/Sources/Protocols/GoatCoreMcpAppClient.swift`: separate client protocol and value types;
  `GoatCoreThreadFeedModels.swift` adds an optional reference to retained MCP entries.
- `GoatCoreModels.swift` adds refusal and remote-outdated errors; `PairingDiagnosis.swift` handles them.
- Red first: `swift build --build-tests -Xswiftc -warnings-as-errors` reported missing `mcpAppRefused`
  and `GoatMcpAppRequest` in `GoatCoreMcpAppContractTests.swift` before the implementation.
- After implementation the same build exited 0; `swift test --skip-build --filter GoatCoreMcpAppContractTests`
  executed 2 tests with 0 failures.
- NOT RUN: document relay, gates, inline view, preview, headless renders and WebKit runtime checks; not implemented.

## Document and gate helpers (partial)

- `apps/mobile-ios/Sources/Features/Thread/McpApp/ThreadMcpAppDocument.swift` and
  `ThreadMcpAppWebView.swift` add an isolated relay, frame navigation restrictions and WebKit wrapper.
- `ThreadMcpAppGates.swift` adds confirmation and size-check helpers, not the complete tool, link,
  message, resource, and share integrations required by the plan.
- Red first: build failed on missing `ThreadMcpAppDocument`, then on missing `ThreadMcpAppGates`.
  The subsequent `swift build --build-tests -Xswiftc -warnings-as-errors` succeeded.
  `swift test --skip-build --filter ThreadMcpAppDocumentTests`: 2 passed; `--filter ThreadMcpAppGatesTests`:
  6 passed, 0 failures.
- NOT RUN: WebKit runtime and simulator (simulator prohibited for this task); tests do not prove WebKit isolation.
- NOT DONE: gate integration, inline view, demo and headless renders. The existing media share presenter discards
  its completion result (`apps/mobile-ios/Sources/Features/Thread/ThreadMediaActions.swift`), so it needs a change
  to report share failures before the download gate can satisfy the plan.

## Inline implementation and verification

Implementation through `7129262b8a3` (the documentation commit follows it):

- `apps/mobile-ios/Sources/Features/Thread/McpApp/ThreadMcpAppBridge.swift:31` checks tool information,
  prompts for non-read-only tools, and routes links, conversation messages, context, and bounded downloads.
  `ThreadDetailViewModel+McpApp.swift:10` queues without consuming the draft; `ThreadMediaActions.swift:112`
  reports share completion or failure while preserving its existing caller.
- `ThreadMcpAppRuntime.swift:33` mints one asset URL per document, creates the host and relay, obtains the
  producing call and refreshes it when the revision or feed changes. `ThreadMcpAppView.swift:4` mounts the
  inline frame, caches its clamped height, bounds active WebViews, and provides reload states.
  `ThreadFeedRetainedItemView.swift:40` requires both the reference and the separate client protocol.
- `PreviewGoatCoreFixtures+ThreadFeed.swift:53` adds the preview item; `PreviewGoatCoreClient+McpApp.swift:33`
  serves a bundled HTML preview as a data URL. Its read and update tools change and read preview-only state.
- `Tests/GoatMobileiOSTests/ThreadMcpAppRenderTests.swift:8` renders three placeholders and four confirmations
  in both palettes. `ImageRenderer` cannot draw WKWebView; it renders the confirmation detail as plain text for
  evidence because headless `ScrollView` omitted its content. Live confirmation detail remains scrollable.
- App messages queue through the same `queueOutboxMessage(threadID:text:attachments:)` the composer uses, after checking the
  conversation is still the one the app was shown in (an earlier draft added a machine-scoped outbox protocol; it was dropped so
  the app reaches the thread exactly as the composer does). `CutoverGatedGoatCoreClient` does not conform to
  `GoatCoreMcpAppClient`, so the feed draws no app until the FFI owners bind it and forward it through that wrapper.
- Red-first: builds failed before implementation on missing `ThreadMediaSharePresenter.shareResult`,
  `ThreadMcpAppBridge`, `ThreadMcpAppViewState`, preview MCP methods, and `ThreadMcpAppRenderFixtures`.
  A regression test also failed because numeric tool permissions were accepted and the tool was called; another
  failed because a URL containing a newline was accepted. Both pass after the fixes.
- `swift build --build-tests -Xswiftc -warnings-as-errors` exited 0 on the final source.
  The filtered contract, preview, bridge, document, gate, host, render, view, share, and affected feed suites
  executed 76 tests with 0 failures. The render test produced 14 PNGs in Light and Dark.
- NOT RUN: iOS-target build, simulator, actual WKWebView/relay/navigation and share-sheet interaction (explicitly
  excluded from this lane); a paired live client pass (FFI binding not present); independent C4 review and CI.

Follow-up `918d931d56d` routes `ui/notifications/request-teardown` through the host teardown before closing.
The warnings-as-errors build and the same 76 filtered tests passed again on that source.
Residual: view disappearance and WebView pool eviction currently dispose immediately; unlike RN's best-effort
unmount, they do not send `ui/resource-teardown`. This lifecycle difference needs a follow-up before claiming
full teardown parity. NOT RUN: live WebKit teardown reply and timeout behavior.

Follow-up `27c08c37264` addresses the unmount limitation above: initialized hosts send one best-effort
`ui/resource-teardown` before disposal on disappearance or pool eviction. The red-first build reported missing
`teardownWithoutWaiting`; the new host test passes. The final warnings-as-errors build exited 0 and the same
filtered suites executed 77 tests with 0 failures. NOT RUN: delivery of the best-effort request to a live WKWebView.

Follow-up `e1e6b8e25af` binds tool, link, resource and download actions to the active document across awaits.
Red first: `testToolCannotRunAfterDocumentChangesDuringConfirmation` failed because the old document still
called the tool; after the fix it and the corresponding link test pass. The final warnings-as-errors build
exited 0 and the filtered suites ran 79 tests with 0 failures. The NOT RUN items above still apply.

## Review (Codex gpt-6.1-terra, xhigh, source only)

- Round 1 on `33cbde3ca34`: FAIL. P1: a replaced web view's late callbacks reached the new document; fixed red-first (the runtime drops
  every callback whose captured generation is not current, `ThreadMcpAppRuntimeTests`). P2: finished request tasks stayed retained;
  fixed (each task clears itself, `testAFinishedRequestIsNotRetained`).
- Round 2 on `243a6cb1012`: PASS, no P0 or P1. Its P2s are fixed before the PR opens: an app's teardown request and a crash restart act
  only on the document that raised them; the retained-task test asserts all five answers arrived.
- A simulator pass of the demo app (relay, navigation, confirmations in WebKit) is NOT RUN: this Mac's load average was about 90.
## Independent review (antigravity gemini-4-neon, xhigh, read-only) on `3f9941858d`: FAIL, 1 P0 and 6 P1

Trunk merged first (`f55e60f2768`, trunk `5c9f9d827f7`). Every finding was checked against source and RN, and every one holds:

| Finding | Fix | Proof |
|---|---|---|
| P0 link preview left on | `allowsLinkPreview = false`, no script pop-ups (`77b1a35a0ed`) | `testTheAppWebViewHasNoLinkPreviewAndCannotOpenWindows` red first (both asserts failed); simulator: long press on a link only selects text |
| P1-1 dead web view reused | `ThreadMcpAppWebContainer` swaps the web view per document; view keyed by document (`2becf6b4e93`) | `testANewDocumentReplacesTheWebViewInPlace` (red = missing API); simulator: a killed WebContent restarts with a fresh document |
| P1-2 download hangs | the answer reaches the app from the sheet's `onDismiss`; the share presenter skips a dismissing sheet (`2becf6b4e93`) | `testADownloadReachesTheShareSheetOnlyAfterTheConfirmationIsGone`, `testAnAnswerResolvesOnlyAfterTheSheetIsGone`; simulator: Save shows the share sheet, dismissing it answers the app |
| P1-3 `machine` on the wire | no frame carries `machine`; `environmentID` picks the connection; `GoatMcpAppWire` builds the params (`417e5dc96b0`) | `GoatMcpAppWireTests` |
| P1-4 load errors unhandled | HTTP >= 400 and unshowable responses cancel and fail, main-frame errors fail, the frame shows loading until it loads, an app that never initializes fails after 20 s; Reload on every failure (`2becf6b4e93`) | `testAFailedAssetResponseIsCancelledAndReported`, `testAFailedLoadOffersReload`, `testAnAppThatNeverInitializesFailsAtItsLoadDeadline`; simulator: unreachable asset shows "Unable to load the Preview app." with Reload |
| P1-5 oversize and teardown flood | the relay sends JSON text and checks 256 KiB in the page; request-teardown counts once (`8eb12351459`, `2becf6b4e93`) | `testATeardownRequestFloodAsksTheScreenOnce` red first (500 calls); `testTheRelayEnvelope`, `testARelayRejectionAnswersTheRequest`; simulator: 300 KB request answered "Message too large." |
| P1-6 no WebKit tests, no iOS build | coordinator relay entry, navigation policy, response policy and container tested on macOS WebKit; iOS Debug app built | the tests above; `xcodebuild -scheme GOAT2NativeDev -destination 'platform=iOS Simulator,name=GOAT Dev iPhone' SWIFT_TREAT_WARNINGS_AS_ERRORS=YES build` BUILD SUCCEEDED |

Simulator pass (`GOAT Dev iPhone`, Debug, `-goat-preview-demo`, Phone Use): frame relay both ways (initialize reply shown), tool
confirmation declined ("Declined by the user.") then allowed, link confirmation declined, message confirmation sent, save
confirmation then share sheet then dismissal (`isError: true`), 300 KB request refused, navigation away and a link tap refused, forged
relay blocked (`SecurityError`), WebContent killed once (fresh restart) and twice ("The app stopped unexpectedly." then Reload), and
`-goat-preview-mcp-unreachable` showing the failed load with Reload.

Open, not in the findings: RN asks with a system alert (`Dialog.alert`, `McpAppWebView.tsx:173-185`); native uses a full sheet,
because an alert's button runs before the alert has gone and would reopen P1-2. NOT RUN: a live host pass (the live client does not
conform to `GoatCoreMcpAppClient` yet).
## Full independent report and fix-check (round 2) on `dacde50f96`

The fix-check closed P0, P1-1, P1-2, P1-3, P1-4 and P1-6. It reopened P1-5 because a request id was not bounded. It also asked for the round-1
P2s that touch the trust boundary, navigation, consent, files and limits. Every row was checked against source and RN; each red is named in its commit.

| Row | Fix | Test |
|---|---|---|
| P1-5 ids | The relay sends a request's id only when it is a string of at most 256 characters or a finite number; the coordinator and the host bound it again; the host checks the byte count before any parse; an oversized message or a missing or oversized id is answered `id: null` with a fixed message, never echoed | `testAHugeRequestIdIsNeverParsedOrEchoed`, `testALongRequestIdIsRefusedWithoutEcho`, `testAMessageOver256KiBIsRefusedWithoutParsing`, `testOversizedRelayMessagesAndIdsAreRejectedWithoutTheirId` |
| P2-1 navigation | fragments ignored; the asset must be http(s) with a host and no credentials or control characters; only the demo client may load a `data:` document | `testNavigationIgnoresFragmentsAndRefusesUnsafeAssets`, `testOnlyTheDemoMayLoadAnInlineDocument` |
| P2-2 relay | constant-time secret, generation must be a number and source a real boolean, handler name, web view identity and `about:blank` sender checked, posts and size changes bound to the document | `testTheEnvelopeRefusesBooleanGenerationAndNumericSource`, `testOnlyTheRelayOnItsOwnPageIsHeard` |
| P2-3 lifecycle | `stop()` shows loading; a view that leaves releases its pool slot (MCP app and live visual); the feed moves the pool with scene phase and memory warnings and gives on-screen slots back | `testAStoppedDocumentShowsLoading`, `testThePoolFollowsTheViewsAndTheApp` |
| P2-4 media | tap-to-play media, inline playback, transparent web view | `testMediaNeedsATap` |
| P2-5 files | a dot-only name saves as `attachment`; a closed share sheet answers the download as RN does | `testADotOnlyDownloadNameIsSaved`, `testADownloadIsAnsweredByHowTheShareSheetClosed` |
| P2-7 late result | a result is counted only when a host took it | `testAResultReadWithoutAHostIsReadAgain` |
| P2-9 dispose | a gone document cancels its requests | `testDisposeCancelsRequestsInFlight` |
| New P2: cancelled loads | `NSURLErrorCancelled` is not a failure | `testACancelledLoadIsNotAFailure` |
| New P2: closing modal | the share sheet waits once for a closing modal, then answers unavailable | UIKit only; NOT RUN on a simulator (see below) |
| New P2: detach | a released web view drops its delegates and user scripts | `testANewDocumentReplacesTheWebViewInPlace` |
| P3-1, P3-2, P3-3, P3-4 | null arguments read as empty; non-JSON answered by the relay; refusals read as RN's messages; unused parameter removed | `testNullToolArgumentsAreEmpty`, `testTheRelayEnvelope`, `testRefusalPreservesWireReasonAndReadsLikeRN` |

Follow-ups (not in this PR):
- P2-6, closed state ("The <server> app was closed" with "Show app"). It is visible parity, not a boundary, and needs RN's copy and button checked against the design.
- P2-8, host context and frame URL parity (`userAgent`, five CSS variables, `?goat-color-scheme=`, the 420 pt first height, `prefersBorder`, server-named placeholders and labels). These are visual and layout parity, and the font and radius variables need the design token mapping.
- The rest of P2-5: the share sheet uses the file's extension, not the app's `mimeType`. The extension decides the type on iOS, so this changes no consent or file path.
- RN asks with a system alert and native uses a sheet: an alert runs its button before it closes, which would reopen P1-2.

Rebuttal, P3-5: the #6680 review follow-ups on this branch were assigned to this PR by the coordinator, so they stay.

NOT RUN: the two simulator steps the fix-check asks for (a 3 MB request id and a download named `..`). `GOAT Dev iPhone` was held by another lane
(`control_lock_denied`), so they go through the coordinator as a gate request. The share-sheet wait for a closing modal is UIKit only and has no macOS test.
