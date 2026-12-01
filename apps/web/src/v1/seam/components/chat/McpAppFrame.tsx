// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/McpAppFrame.tsx @916b5cc.
// Renders an interactive sandboxed MCP App iframe with strict URL sanitization, loading skeleton,
// unavailable/error fallback with retry, and fullscreen toggle with Escape key exit.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useEffect, useState } from "react";
import type { AssetResource, EnvironmentId, ThreadId, TurnItemId } from "@goat/contracts";
import {
  clampMcpAppHeight,
  MCP_APP_DEFAULT_HEIGHT,
  mcpAppAllowAttribute,
  mcpAppFileName,
  type McpAppReference,
} from "@goat/shared/mcpApp";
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

export function McpAppFrame(props: McpAppFrameProps) {
  const { app, environmentId, onFullscreenChange } = props;
  const [fullscreen, setFullscreen] = useState(false);
  const [loadedKey, setLoadedKey] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);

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
    (app ? `${app.server} · ${app.tool}` : "MCP App");
  const frameHeight = clampMcpAppHeight(props.height ?? MCP_APP_DEFAULT_HEIGHT);
  const allowAttr = mcpAppAllowAttribute(app?.permissions) || undefined;

  let resolvedSrc: string | null = null;
  let resolvedHtml: string | null = null;
  let isLoadingAsset = false;
  let errorMessage: string | null = null;

  if (props.src !== undefined) {
    resolvedSrc = sanitizeMcpAppUrl(props.src);
    if (resolvedSrc === null) {
      errorMessage = "App URL is invalid or blocked.";
    }
  } else if (props.html !== undefined) {
    if (typeof props.html === "string" && props.html.trim().length > 0) {
      resolvedHtml = props.html;
    } else {
      errorMessage = "App document is unavailable.";
    }
  } else if (shouldResolveAsset) {
    if (assetState._tag === "Loading") {
      isLoadingAsset = true;
    } else if (assetState._tag === "Success") {
      resolvedSrc = sanitizeMcpAppUrl(assetState.url);
      if (resolvedSrc === null) {
        errorMessage = "App URL is invalid or blocked.";
      }
    } else {
      errorMessage = "MCP app is unavailable.";
    }
  } else {
    errorMessage = "MCP app is unavailable.";
  }

  const frameKey = resolvedSrc ?? (resolvedHtml ? `doc:${resolvedHtml.length}` : null);
  const frameLoaded = frameKey !== null && loadedKey === frameKey;
  const canRenderFrame = errorMessage === null && !isLoadingAsset && frameKey !== null;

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
            aria-label={fullscreen ? "Exit full screen" : "Enter full screen"}
            aria-pressed={fullscreen}
            data-mcp-app-fullscreen-toggle=""
            onClick={() => setFullscreenState(!fullscreen)}
          >
            {fullscreen ? (
              <MinimizeIcon aria-hidden="true" className="size-3.5" />
            ) : (
              <MaximizeIcon aria-hidden="true" className="size-3.5" />
            )}
            <span>{fullscreen ? "Exit full screen" : "Full screen"}</span>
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
            aria-label="Loading MCP app"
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
                <span>{retrying ? "Retrying..." : "Retry"}</span>
              </Button>
            ) : null}
          </div>
        ) : canRenderFrame ? (
          <>
            {!frameLoaded ? (
              <div
                role="status"
                aria-label="Loading MCP app"
                data-mcp-app-skeleton=""
                className="pointer-events-none absolute inset-0 z-10 flex flex-col justify-center gap-2.5 bg-background/95 p-4"
              >
                <div className="h-4 w-1/3 animate-pulse rounded bg-muted" />
                <div className="h-24 w-full animate-pulse rounded-lg bg-muted/70" />
                <div className="h-4 w-2/3 animate-pulse rounded bg-muted/60" />
              </div>
            ) : null}
            <iframe
              title={appTitle}
              sandbox="allow-scripts"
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
