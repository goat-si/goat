# iOS thread feed: MCP apps (ThreadMcpApp)

Lane S7, branch `goat2_nt_ios_s7_mcp_app`. Class C4: a new client contract, and untrusted HTML that can ask the host to run tools,
send messages, open links and save files. Status: PLAN round 2 (round 1 audit FAIL: trust boundary, contract, races).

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
    /// mcp_app_request { threadId, itemId, machine?, request } -> command_result value.
    /// callTool -> mcpCallTool, toolInfo -> mcpToolInfo, readResource -> mcpReadResource, updateModelContext -> empty Data.
    /// A refusal throws GoatCoreError.mcpAppRefused(reason:) with McpAppRequestErrorReason's wire value
    /// (not-an-app, provider-unsupported, session-stopped, tool-not-callable, unsupported-content, request-failed);
    /// remote_outdated throws GoatCoreError.remoteOutdated.
    func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data
    /// create_asset_url { threadId, machine?, attachmentId } -> absolute URL (host base + relativeUrl) and expiresAt.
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
