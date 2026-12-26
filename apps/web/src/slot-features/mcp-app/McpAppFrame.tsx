import { useLatestRef } from "../../lib/useLatest";
// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/McpAppFrame.tsx @916b5cc.
// Renders an interactive sandboxed MCP App iframe with strict URL sanitization, loading skeleton,
// unavailable/error fallback with retry, and fullscreen toggle with Escape key exit.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { AssetResource, EnvironmentId, ThreadId, TurnItemId } from "@goat2/contracts";
import { isKnownTurnItem, type JsonValue, type McpAppRequestBody } from "@goat2/contracts-rs";
import {
  clampMcpAppHeight,
  MCP_APP_DEFAULT_HEIGHT,
  MCP_APP_PROTOCOL_VERSION,
  mcpAppAllowAttribute,
  mcpAppFileName,
  type McpAppReference,
} from "@goat2/client/mcp-app";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { CommandResult, LogLine } from "../../host/wire.ts";
import { useWebT, webT } from "../../i18n/index.ts";
import {
  BlocksIcon,
  MaximizeIcon,
  MinimizeIcon,
  RefreshCwIcon,
  TriangleAlertIcon,
} from "../../components/solar";
import { Button } from "../../components/ui/button";
import { cn } from "../../lib/utils";
import { isMacDesktop } from "../../lib/windowControlsOverlay.ts";
import { useAssetUrlRefresh, useAssetUrlState } from "../../assets/assetUrls.ts";
import { isConfirmDialogActive, requestConfirmDialog } from "../../confirmDialog.ts";

export interface McpAppToolResultPayload {
  readonly content: ReadonlyArray<unknown>;
  readonly structuredContent?: Record<string, unknown> | undefined;
  readonly isError?: boolean | undefined;
}

export interface McpAppFrameProps {
  readonly environmentId?: EnvironmentId;
  readonly threadId?: ThreadId;
  readonly conversationThreadId?: ThreadId;
  readonly itemId?: TurnItemId;
  readonly revision?: string;
  readonly app?: McpAppReference;
  readonly onSendMessage?: ((text: string) => Promise<void>) | undefined;
  readonly awaitingUser?: boolean;
  readonly onFullscreenChange?: (fullscreen: boolean) => void;
  /** Optional producing tool call arguments/result for ui/notifications/tool-input & tool-result. */
  readonly toolArguments?: unknown;
  readonly toolResult?: McpAppToolResultPayload;
  /** Optional direct iframe URL or inline HTML for standalone or test rendering. */
  readonly src?: string | null;
  readonly html?: string | null;
  readonly title?: string;
  readonly height?: number;
}

const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const UNSAFE_SCHEME_RE = /^\s*(?:javascript|vbscript|file):/i;
const HAS_SCHEME_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:/;

/**
 * Validates that a URL is safe to mount in a sandboxed MCP App iframe.
 * Rejects javascript:, vbscript:, file:, control characters, protocol-relative paths,
 * and non-web schemes such as ui://.
 */
export function sanitizeMcpAppUrl(raw: string | null | undefined): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  if (UNSAFE_SCHEME_RE.test(trimmed)) return null;
  if (trimmed.startsWith("//") || trimmed.startsWith("/\\") || trimmed.startsWith("\\/")) {
    return null;
  }
  if (/^data:text\/html\b/i.test(trimmed)) {
    return trimmed;
  }
  if (/^blob:/i.test(trimmed)) {
    try {
      const parsed = new URL(trimmed);
      return parsed.protocol === "blob:" ? trimmed : null;
    } catch {
      return null;
    }
  }
  if (trimmed.startsWith("/")) {
    return trimmed;
  }
  if (!HAS_SCHEME_RE.test(trimmed)) {
    return null;
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      return parsed.toString();
    }
    return null;
  } catch {
    return null;
  }
}

const SANDBOX_ATTR = "allow-scripts allow-forms";
const NO_UNSUBSCRIBE = () => {};
const SUBSCRIBE_NOTHING = () => NO_UNSUBSCRIBE;
const EMPTY_LINES: ReadonlyArray<LogLine> = [];
const GET_EMPTY_LINES = () => EMPTY_LINES;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isJsonRpcId(value: unknown): value is string | number {
  return typeof value === "string" || (typeof value === "number" && Number.isFinite(value));
}

/** Maps host refusals to sanitized messages so internal host details are never exposed to untrusted iframes. */
function sanitizeMcpAppHostError(result: CommandResult): string {
  switch (result.error?.reason) {
    case "not-an-app":
      return "This item does not belong to an MCP app.";
    case "provider-unsupported":
      return "This provider does not support MCP app requests.";
    case "session-stopped":
      return "The session is no longer running.";
    case "tool-not-callable":
      return "This app cannot call that tool.";
    case "unsupported-content":
      return "The requested content format is not supported.";
    default:
      return "Host request failed.";
  }
}

function normalizeToolResultPayload(raw: unknown): McpAppToolResultPayload | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (isRecord(raw) && Array.isArray(raw.content)) {
    return {
      content: raw.content,
      ...(isRecord(raw.structuredContent) ? { structuredContent: raw.structuredContent } : {}),
      ...(raw.isError === true ? { isError: true } : {}),
    };
  }
  if (typeof raw === "string") {
    return { content: [{ type: "text", text: raw }] };
  }
  if (isRecord(raw)) {
    return { content: [], structuredContent: raw };
  }
  return undefined;
}

function extractToolCallFromLines(
  lines: ReadonlyArray<LogLine>,
  itemId: string | undefined,
): { readonly arguments: unknown; readonly result: McpAppToolResultPayload | undefined } | null {
  if (!itemId || lines.length === 0) return null;
  for (let idx = lines.length - 1; idx >= 0; idx -= 1) {
    const line = lines[idx];
    if (!line || line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if (item.id !== itemId || item.type !== "dynamic_tool") continue;
    return {
      arguments: item.input,
      result: normalizeToolResultPayload(item.output),
    };
  }
  return null;
}

function isSafeExternalLinkUrl(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.toString() : null;
  } catch {
    return null;
  }
}

function extractMessageText(params: Record<string, unknown>): string | null {
  if (params.role !== undefined && params.role !== "user") {
    return null;
  }
  if (typeof params.text === "string") {
    const trimmed = params.text.trim();
    return trimmed.length > 0 ? trimmed : null;
  }
  if (params.content === undefined) return null;
  const blocks = Array.isArray(params.content) ? params.content : [params.content];
  if (blocks.length === 0) return null;
  const parts: string[] = [];
  for (const block of blocks) {
    if (!isRecord(block) || block.type !== "text" || typeof block.text !== "string") {
      return null;
    }
    parts.push(block.text);
  }
  const joined = parts.join("\n").trim();
  return joined.length > 0 ? joined : null;
}

/**
 * Validates that a postMessage event origin matches the mounted MCP App iframe's expected origin.
 * Allows `"null"` only for sandboxed srcDoc / data: / blob: / opaque-origin iframes without
 * `allow-same-origin`, and requires an exact origin match for http(s) / same-origin URLs.
 */
export function isAllowedMcpAppMessageOrigin(input: {
  readonly eventOrigin: string;
  readonly resolvedSrc: string | null;
  readonly resolvedHtml: string | null;
  readonly sandbox: string;
  readonly hostOrigin?: string;
}): boolean {
  const { eventOrigin, resolvedSrc, resolvedHtml, sandbox } = input;
  const hasSameOrigin = /\ballow-same-origin\b/i.test(sandbox);
  const isOpaqueDoc =
    resolvedHtml !== null ||
    (resolvedSrc !== null && (/^data:/i.test(resolvedSrc) || /^blob:/i.test(resolvedSrc)));
  if (isOpaqueDoc) {
    return !hasSameOrigin && eventOrigin === "null";
  }
  if (resolvedSrc !== null) {
    const hostOrigin =
      input.hostOrigin ?? (typeof window !== "undefined" ? window.location.origin : "");
    let expectedOrigin: string | null = null;
    try {
      const parsed = resolvedSrc.startsWith("/")
        ? hostOrigin
          ? new URL(resolvedSrc, hostOrigin)
          : null
        : new URL(resolvedSrc);
      if (parsed && (parsed.protocol === "http:" || parsed.protocol === "https:")) {
        expectedOrigin = parsed.origin;
      }
    } catch {
      expectedOrigin = null;
    }
    if (hasSameOrigin) {
      return expectedOrigin !== null && eventOrigin === expectedOrigin;
    }
    // Sandboxed without allow-same-origin: browsers deliver opaque origin "null"; also accept
    // the exact resolved iframe URL origin, rejecting any forged cross-origin sender.
    return eventOrigin === "null" || (expectedOrigin !== null && eventOrigin === expectedOrigin);
  }
  return false;
}

export function McpAppFrame(props: McpAppFrameProps) {
  const { app, environmentId, onFullscreenChange } = props;
  const hostClient = useOptionalHostClient();
  const t = useWebT();
  const [fullscreen, setFullscreen] = useState(false);
  const [stepAsideFor, setStepAsideFor] = useState(props.awaitingUser);
  const [loadedKey, setLoadedKey] = useState<string | null>(null);
  const [documentGeneration, setDocumentGeneration] = useState(0);
  const [navigatedAwayForKey, setNavigatedAwayForKey] = useState<string | null>(null);
  const [closedForKey, setClosedForKey] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);
  const [sizedHeight, setSizedHeight] = useState<{ readonly key: string; readonly height: number } | null>(null);
  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const loadsRef = useRef<{ instanceKey: string | null; count: number }>({ instanceKey: null, count: 0 });

  if (stepAsideFor !== props.awaitingUser) {
    setStepAsideFor(props.awaitingUser);
    if (props.awaitingUser === true && fullscreen) {
      setFullscreen(false);
      onFullscreenChange?.(false);
    }
  }

  // The client's own subscribe (one identity per client), so the store keeps its subscription across renders.
  const subscribeThreadLines =
    hostClient && typeof hostClient.subscribe === "function" ? hostClient.subscribe : SUBSCRIBE_NOTHING;
  const getThreadLinesSnapshot = () => {
    if (!hostClient || !props.threadId || typeof hostClient.getSnapshot !== "function") {
      return EMPTY_LINES;
    }
    return hostClient.getSnapshot().state.threads[props.threadId]?.lines ?? EMPTY_LINES;
  };
  const threadLines = useSyncExternalStore(
    subscribeThreadLines,
    getThreadLinesSnapshot,
    GET_EMPTY_LINES,
  );
  const resolvedToolCall =
    props.toolArguments !== undefined || props.toolResult !== undefined
      ? {
          arguments: props.toolArguments ?? {},
          result: props.toolResult,
        }
      : extractToolCallFromLines(threadLines, props.itemId);

  const resource: AssetResource | null = app
    ? ({
        _tag: "attachment",
        attachmentId: app.attachmentId,
        fileName: mcpAppFileName(app),
        mimeType: "text/html",
        disposition: "inline",
      } as AssetResource)
    : null;

  const shouldResolveAsset = props.src === undefined && props.html === undefined && app !== undefined;
  const assetState = useAssetUrlState(
    shouldResolveAsset ? (environmentId ?? null) : null,
    shouldResolveAsset ? resource : null,
    props.revision ?? null,
  );
  const refreshAsset = useAssetUrlRefresh(
    shouldResolveAsset ? (environmentId ?? null) : null,
    shouldResolveAsset ? resource : null,
    null,
    props.revision ?? null,
  );

  const setFullscreenState = (next: boolean) => {
    setFullscreen(next);
    onFullscreenChange?.(next);
  };

  // ratchet-allow react-effect-hooks -- Exits fullscreen MCP app overlay when Escape is pressed.
  useEffect(() => {
    if (!fullscreen || typeof window === "undefined") return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      setFullscreen(false);
      onFullscreenChange?.(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [fullscreen, onFullscreenChange]);

  const appTitle =
    props.title?.trim() ||
    (app ? `${app.server} · ${app.tool}` : t("mcpApp.defaultTitle"));
  const allowAttr = mcpAppAllowAttribute(app?.permissions) || undefined;

  let resolvedSrc: string | null = null;
  let resolvedHtml: string | null = null;
  let isLoadingAsset = false;
  let errorMessage: string | null = null;

  if (props.src !== undefined) {
    resolvedSrc = sanitizeMcpAppUrl(props.src);
    if (resolvedSrc === null) {
      errorMessage = t("mcpApp.error.invalidUrl");
    }
  } else if (props.html !== undefined) {
    if (typeof props.html === "string" && props.html.trim().length > 0) {
      resolvedHtml = props.html;
    } else {
      errorMessage = t("mcpApp.error.documentUnavailable");
    }
  } else if (shouldResolveAsset) {
    if (assetState._tag === "Loading") {
      isLoadingAsset = true;
    } else if (assetState._tag === "Success") {
      resolvedSrc = sanitizeMcpAppUrl(assetState.url);
      if (resolvedSrc === null) {
        errorMessage = t("mcpApp.error.invalidUrl");
      }
    } else {
      errorMessage = t("mcpApp.error.unavailable");
    }
  } else {
    errorMessage = t("mcpApp.error.unavailable");
  }

  const frameKey = resolvedSrc ?? (resolvedHtml ? `doc:${resolvedHtml.length}` : null);
  const instanceKey = frameKey !== null ? `${frameKey}#gen:${documentGeneration}` : null;
  const navigatedAway = instanceKey !== null && navigatedAwayForKey === instanceKey;
  const closed = instanceKey !== null && closedForKey === instanceKey;
  const frameLoaded = instanceKey !== null && loadedKey === instanceKey;
  const canRenderFrame =
    errorMessage === null && !isLoadingAsset && instanceKey !== null && !navigatedAway && !closed;
  const effectiveDynamicHeight =
    frameKey !== null && sizedHeight?.key === frameKey ? sizedHeight.height : null;
  const frameHeight = clampMcpAppHeight(
    effectiveDynamicHeight ?? props.height ?? MCP_APP_DEFAULT_HEIGHT,
  );

  const reopenApp = () => {
    setNavigatedAwayForKey(null);
    setClosedForKey(null);
    setLoadedKey(null);
    setDocumentGeneration((gen) => gen + 1);
  };

  const handleFrameLoad = () => {
    if (instanceKey === null) return;
    if (loadsRef.current.instanceKey !== instanceKey) {
      loadsRef.current = { instanceKey, count: 0 };
    }
    loadsRef.current.count += 1;
    if (loadsRef.current.count > 1) {
      // Navigation retains the frame's contentWindow: stop immediately on a second load so a
      // navigated third-party page can never inherit the MCP bridge.
      if (fullscreen) setFullscreenState(false);
      setNavigatedAwayForKey(instanceKey);
      return;
    }
    setLoadedKey(instanceKey);
  };

  const bridgeRef = useLatestRef({
    hostClient,
    app,
    threadId: props.threadId,
    conversationThreadId: props.conversationThreadId,
    itemId: props.itemId,
    onSendMessage: props.onSendMessage,
    awaitingUser: props.awaitingUser === true,
    resolvedSrc,
    resolvedHtml,
    frameKey,
    instanceKey,
    fullscreen,
    toolCall: resolvedToolCall,
    setFullscreenState,
  });

  const sessionRef = useRef<{
    initialized: boolean;
    toolInputSent: boolean;
    toolResultSent: boolean;
    targetOrigin: string;
    contentWindow: MessageEventSource | null;
  }>({
    initialized: false,
    toolInputSent: false,
    toolResultSent: false,
    targetOrigin: "*",
    contentWindow: null,
  });

  // ratchet-allow react-effect-hooks -- Pushes tool-input/tool-result notifications to an initialized MCP App frame when its producing tool call completes.
  useEffect(() => {
    const session = sessionRef.current;
    const toolCall = resolvedToolCall;
    if (!session.initialized || !toolCall) return;
    const win = iframeRef.current?.contentWindow;
    if (!win || win !== session.contentWindow) return;
    if (!session.toolInputSent) {
      session.toolInputSent = true;
      win.postMessage(
        {
          jsonrpc: "2.0",
          method: "ui/notifications/tool-input",
          params: { arguments: toolCall.arguments ?? {} },
        },
        session.targetOrigin,
      );
    }
    if (!session.toolResultSent && toolCall.result !== undefined) {
      session.toolResultSent = true;
      win.postMessage(
        {
          jsonrpc: "2.0",
          method: "ui/notifications/tool-result",
          params: toolCall.result,
        },
        session.targetOrigin,
      );
    }
  }, [resolvedToolCall]);

  // ratchet-allow react-effect-hooks -- Subscribes to window postMessage JSON-RPC 2.0 events from the mounted MCP App iframe.
  useEffect(() => {
    if (!canRenderFrame || typeof window === "undefined") return;
    let disposed = false;
    sessionRef.current = {
      initialized: false,
      toolInputSent: false,
      toolResultSent: false,
      targetOrigin: "*",
      contentWindow: null,
    };

    const onMessage = (event: MessageEvent) => {
      const iframe = iframeRef.current;
      const contentWindow = iframe?.contentWindow ?? null;
      if (!contentWindow || event.source !== contentWindow) return;

      const current = bridgeRef.current;
      const sandbox = iframe?.getAttribute("sandbox") ?? SANDBOX_ATTR;
      if (
        !isAllowedMcpAppMessageOrigin({
          eventOrigin: event.origin,
          resolvedSrc: current.resolvedSrc,
          resolvedHtml: current.resolvedHtml,
          sandbox,
        })
      ) {
        return;
      }

      const data = event.data;
      if (!isRecord(data) || data.jsonrpc !== "2.0" || typeof data.method !== "string") {
        return;
      }

      const id = isJsonRpcId(data.id) ? data.id : null;
      const method = data.method;
      const params = isRecord(data.params) ? data.params : {};
      const replyTargetOrigin = event.origin && event.origin !== "null" ? event.origin : "*";

      const postReply = (payload: Record<string, unknown>) => {
        if (disposed) return;
        const win = iframeRef.current?.contentWindow;
        if (!win || win !== contentWindow) return;
        win.postMessage({ jsonrpc: "2.0", ...payload }, replyTargetOrigin);
      };
      const notify = (notifyMethod: string, notifyParams: Record<string, unknown>) => {
        postReply({ method: notifyMethod, params: notifyParams });
      };
      const respond = (result: unknown) => {
        if (id !== null) postReply({ id, result });
      };
      const fail = (code: number, message: string) => {
        if (id !== null) postReply({ id, error: { code, message } });
      };

      const askUserConsent = async (prompt: string): Promise<"approved" | "declined" | "unavailable"> => {
        if (bridgeRef.current.fullscreen) {
          bridgeRef.current.setFullscreenState(false);
        }
        const pending = requestConfirmDialog(prompt);
        if (pending === undefined) return "unavailable";
        const approved = await pending;
        return approved === true ? "approved" : "declined";
      };

      const dispatchHost = async (request: McpAppRequestBody): Promise<CommandResult | null> => {
        const snap = bridgeRef.current;
        if (!snap.threadId || !snap.itemId) {
          fail(-32000, "MCP app is missing thread or item context.");
          return null;
        }
        const client = snap.hostClient;
        if (!client) {
          fail(-32000, "Host is not connected.");
          return null;
        }
        if (
          typeof client.getSnapshot === "function" &&
          client.getSnapshot().connection !== "open"
        ) {
          fail(-32000, "Host connection is closed.");
          return null;
        }
        try {
          const result =
            typeof client.mcpAppRequest === "function"
              ? await client.mcpAppRequest({
                  threadId: snap.threadId,
                  itemId: snap.itemId,
                  request,
                })
              : await client.command({
                  type: "mcp_app_request",
                  threadId: snap.threadId,
                  itemId: snap.itemId,
                  request,
                });
          if (!result.ok) {
            fail(-32000, sanitizeMcpAppHostError(result));
            return null;
          }
          return result;
        } catch {
          fail(-32000, "Host request failed.");
          return null;
        }
      };

      switch (method) {
        case "ui/initialize": {
          respond({
            protocolVersion: MCP_APP_PROTOCOL_VERSION,
            hostInfo: { name: "goat2", version: "2" },
            hostCapabilities: {
              openLinks: {},
              serverTools: {},
              serverResources: {},
              message: { text: {} },
              updateModelContext: { text: {}, structuredContent: {} },
            },
            hostContext: {
              displayMode: current.fullscreen ? "fullscreen" : "inline",
              availableDisplayModes: current.awaitingUser ? ["inline"] : ["inline", "fullscreen"],
            },
          });
          return;
        }
        case "ping": {
          respond({});
          return;
        }
        case "ui/notifications/initialized": {
          const session = sessionRef.current;
          session.initialized = true;
          session.targetOrigin = replyTargetOrigin;
          session.contentWindow = contentWindow;
          const toolCall = bridgeRef.current.toolCall;
          if (toolCall && !session.toolInputSent) {
            session.toolInputSent = true;
            notify("ui/notifications/tool-input", { arguments: toolCall.arguments ?? {} });
          }
          if (toolCall?.result !== undefined && !session.toolResultSent) {
            session.toolResultSent = true;
            notify("ui/notifications/tool-result", { ...toolCall.result });
          }
          return;
        }
        case "ui/notifications/request-teardown": {
          if (bridgeRef.current.fullscreen) {
            bridgeRef.current.setFullscreenState(false);
            return;
          }
          disposed = true;
          if (bridgeRef.current.instanceKey !== null) {
            setClosedForKey(bridgeRef.current.instanceKey);
          }
          return;
        }
        case "ui/size-changed":
        case "ui/notifications/size-changed": {
          const height = params.height;
          if (typeof height === "number" && Number.isFinite(height)) {
            const clamped = clampMcpAppHeight(height);
            if (!current.fullscreen && current.frameKey !== null) {
              setSizedHeight({ key: current.frameKey, height: clamped });
            }
            respond({ height: clamped });
            return;
          }
          if (id !== null) {
            fail(-32602, "size-changed requires a finite numeric height.");
          }
          return;
        }
        case "ui/request-display-mode": {
          const requestedMode = params.mode;
          if (requestedMode !== "inline" && requestedMode !== "fullscreen") {
            fail(-32602, "request-display-mode requires inline or fullscreen mode.");
            return;
          }
          if (requestedMode === "fullscreen") {
            const hasActivation =
              typeof navigator !== "undefined" &&
              (navigator as Navigator & { readonly userActivation?: { readonly isActive: boolean } })
                .userActivation?.isActive === true;
            if (
              bridgeRef.current.awaitingUser ||
              isConfirmDialogActive() ||
              document.activeElement !== iframe ||
              !hasActivation
            ) {
              respond({ mode: bridgeRef.current.fullscreen ? "fullscreen" : "inline" });
              return;
            }
            bridgeRef.current.setFullscreenState(true);
            respond({ mode: "fullscreen" });
            return;
          }
          bridgeRef.current.setFullscreenState(false);
          respond({ mode: "inline" });
          return;
        }
        case "ui/open-link": {
          const safeUrl = isSafeExternalLinkUrl(params.url);
          if (!safeUrl) {
            fail(-32602, "ui/open-link requires an http or https URL.");
            return;
          }
          const hasActivation =
            typeof navigator !== "undefined" &&
            (navigator as Navigator & { readonly userActivation?: { readonly isActive: boolean } })
              .userActivation?.isActive === true;
          if (document.activeElement !== iframe || !hasActivation) {
            fail(-32000, "Links open only from a click in the app.");
            return;
          }
          const openExternal = typeof window !== "undefined" ? window.goat2Desktop?.openExternal : undefined;
          if (typeof openExternal === "function") {
            void openExternal(safeUrl).catch(() => undefined);
          } else {
            window.open(safeUrl, "_blank", "noopener,noreferrer");
          }
          respond({});
          return;
        }
        case "tools/call": {
          const name = typeof params.name === "string" ? params.name.trim() : "";
          const rawArgs = params.arguments;
          if (!name || (rawArgs !== undefined && !isRecord(rawArgs))) {
            fail(-32602, "tools/call requires a non-empty tool name and object arguments.");
            return;
          }
          const callArgs = (rawArgs as Record<string, unknown> | undefined) ?? {};
          const serverLabel = current.app?.server ?? "MCP App";
          void (async () => {
            const infoResult = await dispatchHost({ op: "tool_info", name });
            if (!infoResult) return;
            const info = infoResult.value?.mcpToolInfo;
            if (!info?.callable) {
              fail(-32000, "This app cannot call that tool.");
              return;
            }
            if (!info.readOnly) {
              const prompt = `${webT("mcpApp.confirmCallTool", { server: serverLabel, tool: info.title ?? name })}\n${JSON.stringify(callArgs, null, 2)}`;
              const decision = await askUserConsent(prompt);
              if (decision === "unavailable") {
                fail(-32000, "Approval is not available here.");
                return;
              }
              if (decision !== "approved") {
                fail(-32000, "Declined by the user.");
                return;
              }
            }
            const callResult = await dispatchHost({
              op: "call_tool",
              name,
              arguments: callArgs,
            });
            if (callResult) respond(callResult.value?.mcpCallTool ?? { content: [] });
          })();
          return;
        }
        case "tools/info":
        case "ui/tool-info": {
          const name = typeof params.name === "string" ? params.name.trim() : "";
          if (!name) {
            fail(-32602, `${method} requires a non-empty tool name.`);
            return;
          }
          void dispatchHost({ op: "tool_info", name }).then((result) => {
            if (result) {
              respond(result.value?.mcpToolInfo ?? { callable: false, readOnly: false });
            }
          });
          return;
        }
        case "resources/read": {
          const uri = typeof params.uri === "string" ? params.uri.trim() : "";
          if (!uri) {
            fail(-32602, "resources/read requires a non-empty uri.");
            return;
          }
          void dispatchHost({ op: "read_resource", uri }).then((result) => {
            if (result) respond(result.value?.mcpReadResource ?? { contents: [] });
          });
          return;
        }
        case "ui/update-model-context": {
          const content = params.content;
          const structured = params.structuredContent;
          if (
            (content !== undefined && !Array.isArray(content)) ||
            (structured !== undefined && !isRecord(structured))
          ) {
            fail(-32602, "ui/update-model-context requires array content or object structuredContent.");
            return;
          }
          const convThreadId = current.conversationThreadId ?? current.threadId;
          if (!convThreadId) {
            fail(-32000, "MCP app is missing conversation thread context.");
            return;
          }
          void dispatchHost({
            op: "update_model_context",
            conversationThreadId: convThreadId,
            ...(content !== undefined ? { content: content as Array<JsonValue> } : {}),
            ...(structured !== undefined
              ? { structuredContent: structured as Record<string, unknown> }
              : {}),
          }).then((result) => {
            if (result) respond({});
          });
          return;
        }
        case "ui/message": {
          const text = extractMessageText(params);
          if (text === null) {
            fail(-32602, "ui/message requires non-empty user text content.");
            return;
          }
          const sendMessage = current.onSendMessage;
          if (!sendMessage) {
            fail(-32000, "Messages are not available here.");
            return;
          }
          const serverLabel = current.app?.server ?? "MCP App";
          void (async () => {
            const decision = await askUserConsent(
              `${webT("mcpApp.confirmSendMessage", { server: serverLabel })}\n${text}`,
            );
            if (decision === "unavailable") {
              fail(-32000, "Approval is not available here.");
              return;
            }
            if (decision !== "approved") {
              fail(-32000, "Declined by the user.");
              return;
            }
            try {
              await sendMessage(text);
              respond({});
            } catch {
              fail(-32000, "Failed to send message.");
            }
          })();
          return;
        }
        default: {
          fail(-32601, `Method not found: ${method}`);
        }
      }
    };

    window.addEventListener("message", onMessage);
    return () => {
      disposed = true;
      window.removeEventListener("message", onMessage);
    };
  }, [canRenderFrame, instanceKey]);

  const handleRetry = () => {
    if (!shouldResolveAsset || retrying) return;
    setRetrying(true);
    void refreshAsset().finally(() => setRetrying(false));
  };

  return (
    <section
      aria-label={appTitle}
      role={fullscreen ? "dialog" : undefined}
      aria-modal={fullscreen ? true : undefined}
      data-mcp-app-frame=""
      data-fullscreen={fullscreen ? "true" : "false"}
      className={cn(
        "min-w-0 overflow-hidden border border-border/70 bg-card/50 text-foreground",
        fullscreen
          ? "fixed inset-0 z-50 flex flex-col rounded-none bg-background"
          : "rounded-(--radius-card) shadow-xs",
      )}
    >
      <header
        data-topbar={fullscreen ? "" : undefined}
        className="flex items-center justify-between gap-2 border-b border-border/60 bg-background/80 px-3 py-2"
        style={
          fullscreen
            ? {
                minHeight: 40,
                paddingLeft: isMacDesktop()
                  ? 84
                  : "max(12px, calc(var(--workspace-native-controls-left-inset, 0px) + 8px))",
                paddingRight: isMacDesktop()
                  ? 12
                  : "max(12px, var(--workspace-native-controls-inset, 0px))",
              }
            : undefined
        }
      >
        <div className="flex min-w-0 items-center gap-2">
          <BlocksIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
          <span className="truncate text-xs font-medium text-foreground">{appTitle}</span>
          {app?.resourceUri ? (
            <span className="hidden truncate font-mono text-3xs text-muted-foreground sm:inline">
              {app.resourceUri}
            </span>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <Button
            type="button"
            size="xs"
            variant="ghost"
            aria-label={fullscreen ? t("mcpApp.exitFullscreen") : t("mcpApp.enterFullscreen")}
            aria-pressed={fullscreen}
            disabled={!fullscreen && props.awaitingUser === true}
            data-mcp-app-fullscreen-toggle=""
            onClick={() => {
              if (!fullscreen && props.awaitingUser === true) return;
              setFullscreenState(!fullscreen);
            }}
          >
            {fullscreen ? (
              <MinimizeIcon aria-hidden="true" className="size-3.5" />
            ) : (
              <MaximizeIcon aria-hidden="true" className="size-3.5" />
            )}
            <span>{fullscreen ? t("mcpApp.exitFullscreen") : t("mcpApp.fullscreen")}</span>
          </Button>
        </div>
      </header>

      <div
        className={cn("relative w-full bg-background", fullscreen && "min-h-0 flex-1")}
        style={fullscreen ? undefined : { height: frameHeight }}
      >
        {isLoadingAsset ? (
          <div
            role="status"
            aria-label={t("mcpApp.loadingAria")}
            data-mcp-app-skeleton=""
            className="flex size-full flex-col justify-center gap-2.5 p-4"
          >
            <div className="h-4 w-1/3 animate-pulse rounded-sm bg-muted" />
            <div className="h-24 w-full animate-pulse rounded-lg bg-muted/70" />
            <div className="h-4 w-2/3 animate-pulse rounded-sm bg-muted/60" />
          </div>
        ) : errorMessage !== null ? (
          <div
            role="alert"
            data-mcp-app-error=""
            className="flex size-full flex-col items-center justify-center gap-2 px-4 py-6 text-center text-xs text-muted-foreground"
          >
            <TriangleAlertIcon aria-hidden="true" className="size-4 text-muted-foreground" />
            <p>{errorMessage}</p>
            {shouldResolveAsset ? (
              <Button
                type="button"
                size="xs"
                variant="outline"
                disabled={retrying}
                onClick={handleRetry}
              >
                <RefreshCwIcon aria-hidden="true" className="size-3" />
                <span>{retrying ? t("mcpApp.action.retrying") : t("mcpApp.action.retry")}</span>
              </Button>
            ) : null}
          </div>
        ) : navigatedAway ? (
          <div
            role="status"
            data-mcp-app-stopped=""
            className="flex size-full flex-col items-center justify-center gap-2 px-4 py-6 text-center text-xs text-muted-foreground"
          >
            <TriangleAlertIcon aria-hidden="true" className="size-4 text-muted-foreground" />
            <p>{t("mcpApp.stoppedNavigated")}</p>
            <Button type="button" size="xs" variant="outline" data-mcp-app-reopen="" onClick={reopenApp}>
              <RefreshCwIcon aria-hidden="true" className="size-3" />
              <span>{t("mcpApp.action.reopen")}</span>
            </Button>
          </div>
        ) : closed ? (
          <div
            role="status"
            data-mcp-app-closed=""
            className="flex size-full flex-col items-center justify-center gap-2 px-4 py-6 text-center text-xs text-muted-foreground"
          >
            <p>{t("mcpApp.closed")}</p>
            <Button type="button" size="xs" variant="outline" data-mcp-app-show="" onClick={reopenApp}>
              <span>{t("mcpApp.action.showApp")}</span>
            </Button>
          </div>
        ) : canRenderFrame ? (
          <>
            {!frameLoaded ? (
              <div
                role="status"
                aria-label={t("mcpApp.loadingAria")}
                data-mcp-app-skeleton=""
                className="pointer-events-none absolute inset-0 z-10 flex flex-col justify-center gap-2.5 bg-background/95 p-4"
              >
                <div className="h-4 w-1/3 animate-pulse rounded-sm bg-muted" />
                <div className="h-24 w-full animate-pulse rounded-lg bg-muted/70" />
                <div className="h-4 w-2/3 animate-pulse rounded-sm bg-muted/60" />
              </div>
            ) : null}
            <iframe
              key={instanceKey}
              ref={iframeRef}
              title={appTitle}
              sandbox={SANDBOX_ATTR}
              referrerPolicy="no-referrer"
              allow={allowAttr}
              src={resolvedSrc ?? undefined}
              srcDoc={resolvedHtml ?? undefined}
              onLoad={handleFrameLoad}
              className="block size-full border-0 bg-background"
            />
          </>
        ) : null}
      </div>
    </section>
  );
}
