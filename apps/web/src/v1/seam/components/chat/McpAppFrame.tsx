// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/McpAppFrame.tsx @916b5cc.
// Renders an interactive sandboxed MCP App iframe with strict URL sanitization, loading skeleton,
// unavailable/error fallback with retry, and fullscreen toggle with Escape key exit.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useEffect, useRef, useState } from "react";
import type { AssetResource, EnvironmentId, ThreadId, TurnItemId } from "@goat/contracts";
import type { JsonValue, McpAppRequestBody } from "@goat2/contracts-rs";
import {
  clampMcpAppHeight,
  MCP_APP_DEFAULT_HEIGHT,
  MCP_APP_PROTOCOL_VERSION,
  mcpAppAllowAttribute,
  mcpAppFileName,
  type McpAppReference,
} from "@goat/shared/mcpApp";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import type { CommandResult } from "../../../../host/wire.ts";
import { useWebT } from "../../../../i18n/index.ts";
import {
  BlocksIcon,
  MaximizeIcon,
  MinimizeIcon,
  RefreshCwIcon,
  TriangleAlertIcon,
} from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { cn } from "../../../lib/utils";
import { useAssetUrlRefresh, useAssetUrlState } from "../../assets/assetUrls.ts";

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

const SANDBOX_ATTR = "allow-scripts";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isJsonRpcId(value: unknown): value is string | number {
  return typeof value === "string" || (typeof value === "number" && Number.isFinite(value));
}

function formatHostError(result: CommandResult): string {
  const err = result.error;
  if (!err) return "Host request failed.";
  const msg = err.message?.trim() || "Host request failed.";
  const reason = err.reason?.trim();
  if (reason && !msg.includes(reason)) {
    return `${msg} (${reason})`;
  }
  return msg;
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
  const [loadedKey, setLoadedKey] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);
  const [sizedHeight, setSizedHeight] = useState<{ readonly key: string; readonly height: number } | null>(null);
  const iframeRef = useRef<HTMLIFrameElement | null>(null);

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
  const frameLoaded = frameKey !== null && loadedKey === frameKey;
  const canRenderFrame = errorMessage === null && !isLoadingAsset && frameKey !== null;
  const effectiveDynamicHeight =
    frameKey !== null && sizedHeight?.key === frameKey ? sizedHeight.height : null;
  const frameHeight = clampMcpAppHeight(
    effectiveDynamicHeight ?? props.height ?? MCP_APP_DEFAULT_HEIGHT,
  );

  const bridgeRef = useRef({
    hostClient,
    threadId: props.threadId,
    conversationThreadId: props.conversationThreadId,
    itemId: props.itemId,
    onSendMessage: props.onSendMessage,
    resolvedSrc,
    resolvedHtml,
    frameKey,
    fullscreen,
  });
  bridgeRef.current = {
    hostClient,
    threadId: props.threadId,
    conversationThreadId: props.conversationThreadId,
    itemId: props.itemId,
    onSendMessage: props.onSendMessage,
    resolvedSrc,
    resolvedHtml,
    frameKey,
    fullscreen,
  };

  // ratchet-allow react-effect-hooks -- Subscribes to window postMessage JSON-RPC 2.0 events from the mounted MCP App iframe.
  useEffect(() => {
    if (!canRenderFrame || typeof window === "undefined") return;
    let disposed = false;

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
      const respond = (result: unknown) => {
        if (id !== null) postReply({ id, result });
      };
      const fail = (code: number, message: string) => {
        if (id !== null) postReply({ id, error: { code, message } });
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
            fail(-32000, formatHostError(result));
            return null;
          }
          return result;
        } catch (err: unknown) {
          fail(
            -32000,
            err instanceof Error && err.message.trim() ? err.message : "Host request failed.",
          );
          return null;
        }
      };

      switch (method) {
        case "ui/initialize": {
          const requestedVersion =
            typeof params.protocolVersion === "string" && params.protocolVersion.trim()
              ? params.protocolVersion.trim()
              : MCP_APP_PROTOCOL_VERSION;
          respond({
            protocolVersion: requestedVersion,
            hostInfo: { name: "goat", version: "2" },
            hostCapabilities: {
              serverTools: {},
              serverResources: {},
              message: { text: {} },
              updateModelContext: { text: {}, structuredContent: {} },
            },
            hostContext: {
              displayMode: current.fullscreen ? "fullscreen" : "inline",
              availableDisplayModes: ["inline", "fullscreen"],
            },
          });
          return;
        }
        case "ping": {
          respond({});
          return;
        }
        case "ui/notifications/initialized": {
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
        case "tools/call": {
          const name = typeof params.name === "string" ? params.name.trim() : "";
          const rawArgs = params.arguments;
          if (!name || (rawArgs !== undefined && !isRecord(rawArgs))) {
            fail(-32602, "tools/call requires a non-empty tool name and object arguments.");
            return;
          }
          void dispatchHost({
            op: "call_tool",
            name,
            arguments: (rawArgs as Record<string, unknown> | undefined) ?? {},
          }).then((result) => {
            if (result) respond(result.value?.mcpCallTool ?? { content: [] });
          });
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
          void Promise.resolve()
            .then(() => sendMessage(text))
            .then(
              () => respond({}),
              (err: unknown) =>
                fail(
                  -32000,
                  err instanceof Error && err.message.trim()
                    ? err.message
                    : "Failed to send message.",
                ),
            );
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
  }, [canRenderFrame]);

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
          : "rounded-xl shadow-xs",
      )}
    >
      <header className="flex items-center justify-between gap-2 border-b border-border/60 bg-background/80 px-3 py-2">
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
            data-mcp-app-fullscreen-toggle=""
            onClick={() => setFullscreenState(!fullscreen)}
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
            <div className="h-4 w-1/3 animate-pulse rounded bg-muted" />
            <div className="h-24 w-full animate-pulse rounded-lg bg-muted/70" />
            <div className="h-4 w-2/3 animate-pulse rounded bg-muted/60" />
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
        ) : canRenderFrame ? (
          <>
            {!frameLoaded ? (
              <div
                role="status"
                aria-label={t("mcpApp.loadingAria")}
                data-mcp-app-skeleton=""
                className="pointer-events-none absolute inset-0 z-10 flex flex-col justify-center gap-2.5 bg-background/95 p-4"
              >
                <div className="h-4 w-1/3 animate-pulse rounded bg-muted" />
                <div className="h-24 w-full animate-pulse rounded-lg bg-muted/70" />
                <div className="h-4 w-2/3 animate-pulse rounded bg-muted/60" />
              </div>
            ) : null}
            <iframe
              ref={iframeRef}
              title={appTitle}
              sandbox={SANDBOX_ATTR}
              referrerPolicy="no-referrer"
              allow={allowAttr}
              src={resolvedSrc ?? undefined}
              srcDoc={resolvedHtml ?? undefined}
              onLoad={() => setLoadedKey(frameKey)}
              className="block size-full border-0 bg-background"
            />
          </>
        ) : null}
      </div>
    </section>
  );
}
