# iOS thread feed: MCP apps (ThreadMcpApp)

Lane S7, branch `goat2_nt_ios_s7_mcp_app` (from #6680's head). Class C4: a new client contract, and untrusted HTML that can ask the
host to run tools, send messages, open links and save files. Status: PLAN, waiting for audit.

## What RN does

- Inline in the feed: `thread-feed/renderFeedEntry.tsx:211-224` renders `ThreadMcpApp` for an `mcp-app` entry
  (`features/threads/McpAppWebView.tsx:202-789`). Fullscreen: route `ThreadMcpApp` (`Stack.tsx:963-969`,
  `McpAppFullscreenScreen.tsx`), pushed from the inline view on `ui/request-display-mode` (`McpAppWebView.tsx:560-600`).
- The host speaks MCP Apps JSON-RPC (`client-runtime/src/mcpApps/host.ts:172-490`, protocol `2026-01-26`): requests
  `ui/initialize`, `ping`, `tools/call`, `resources/read`, `ui/open-link`, `ui/message`, `ui/request-display-mode`,
  `ui/update-model-context`, `ui/download-file`; notifications `ui/notifications/initialized`, `size-changed`, `request-teardown`;
  the host sends `ui/notifications/tool-input` / `tool-result` for the producing call and `ui/resource-teardown` before it goes away.
- Gates (`McpAppWebView.tsx:487-640`): a tool the app may not call is refused; a tool that is not read-only asks
  "Allow <server> to run <title>?" with the arguments; links ask "Open a link from <server>?"; messages ask
  "Send this message from <server>?" and queue on the conversation; downloads ask "Save a file from <server>?"; fullscreen only after
  a real user tap in the app, never while the thread waits on an approval or a question.
- Client calls: `mcpApps.callTool`, `mcpApps.toolInfo`, `mcpApps.readResource`, `mcpApps.updateModelContext`
  (`contracts/src/rpc.ts:561-564,1648-1670`, shapes `contracts/src/mcpApps.ts:11-58`), the producing item's input and output
  (`orchestrationEnvironment.turnItem`), and the app's HTML asset URL (`useAssetUrlState`, render intent `mcp-app`).

## Native today

`ThreadFeedRetainedItemView` draws `.mcpApp(attachmentID:title:)` with `LiveHtmlWebView(mode: .mcpApp)` when
`threadFeedAttachmentURL` resolves (never, today). The hardened web view relays app messages, but `parseMcpAppMessage`
narrows them to six cases (`LiveHtmlTypes.swift:77-84`) and no host answers them. The route `.threadMcpApp(ref, itemId:)` exists
with no destination.

## Wiring (each layer lands in the same PR)

| Layer | Change |
|---|---|
| Core | `ThreadMcpAppHost`: a port of `host.ts` (receive, request and notification handling, tool call hand-off, host context, teardown with timeout, download parsing). Pure Swift over `JSONSerialization`, no view code. |
| Contract | `GoatMcpAppReference` (attachment, server, tool, resource URI, CSP domains, permissions, prefersBorder) carried on the feed's MCP app item, added beside the existing fields. `GoatCoreClientProtocol`: `mcpAppToolInfo`, `mcpAppCallTool`, `mcpAppReadResource`, `mcpAppUpdateModelContext`, `loadMcpAppToolCall` (the producing item's arguments and result), `mcpAppAssetURL`, and `canHostMcpApps`. JSON travels as `Data` in the wire shape above. Defaults throw `coreBindingNotAttached` and `canHostMcpApps` is false, so the feed draws nothing it cannot run. |
| Bridge | The web view hands the raw message, its secret check and the user-activation flag to the host instead of the six-case parse; the host's replies go back through `LiveHtmlMcpChannel`. |
| UI | `ThreadMcpAppView` inline (height from size-changed, capped like RN, border when the app prefers one) with the four confirmations as RN words them; messages queue through the thread's outbox send; links through the app's link opener; downloads through the share sheet. Fullscreen: `ThreadMcpAppScreen` behind `.threadMcpApp`, registered from the Thread feature. |
| Defaults and demo | The demo client serves one small MCP app on the scaffold thread (a read-only tool and a tool that needs approval), so the confirmations and fullscreen can be shown. |

Hooks in files I do not own: the route registration call in `GoatAppDestinations.swift` (shell). The Rust FFI owners bind the
six client calls as written.

## Checks

Red-first: host JSON-RPC cases ported from `client-runtime/src/mcpApps/host.test.ts`, each gate (refused tool, read-only tool
without a prompt, prompted tool declined and allowed, link, message, download, fullscreen without a tap and while awaiting the user),
the throwing defaults, and the feed drawing nothing while `canHostMcpApps` is false. Then the warnings-as-errors build, the full
suite, the generic iOS build, discipline, headless renders of the inline app and a confirmation, and an independent review.
