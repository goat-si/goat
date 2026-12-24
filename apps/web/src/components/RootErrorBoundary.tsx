// Root React ErrorBoundary for GOAT 2 (UX-STATE-01): catches unexpected render crashes with
// clear recovery actions (Reload app, Try again, Copy error details) and self-contained neutral
// styling that remains legible even if CSS or theme variables fail to load.
import { Component, useEffect, type ErrorInfo, type ReactNode } from "react";
import { t as webT, type WebTranslationKey } from "../i18n/index.ts";

export interface RootErrorBoundaryProps {
  readonly children?: ReactNode;
  readonly onReload?: () => void;
  readonly route?: string;
}

const guardPrefix = "goat2:chunk-reload:";
// A route's reload guard says what owns it: a deferred surface whose chunk failed (`surface:<reloadGuard>`), or "1" for
// any other chunk error (a lazy route's, and every guard older builds wrote). Only its owner rendering clears it.
const lazyOwner = "1";
const surfaceOwnerPrefix = "surface:";

export function isChunkLoadError(error: unknown): boolean {
  if (!(error instanceof Error)) return false;
  return error.name === "ChunkLoadError" || /(?:failed to fetch dynamically imported module|error loading dynamically imported module|importing a module script failed|loading (?:css )?chunk .+ failed|unable to preload css)/i.test(error.message);
}

export function hasChunkReloadGuard(route: string): boolean {
  try { return sessionStorage.getItem(guardPrefix + route) !== null; } catch { return false; }
}

/** Reloads the page once for a chunk error on `route`; the guard stays set, with its owner, until that owner renders. */
export function reloadChunkOnce(route: string, reload: () => void, owner: string = lazyOwner): void {
  try {
    const key = guardPrefix + route;
    if (sessionStorage.getItem(key)) return;
    sessionStorage.setItem(key, owner);
  } catch { return; }
  reload();
}

/** Place inside the Suspense containing the lazy component, after it. A guard a deferred surface owns stays set. */
export function LazyRouteLoaded({ route }: { route: string }) {
  // ratchet-allow react-effect-hooks -- clear the reload guard only after the lazy content commits successfully.
  useEffect(() => {
    try {
      const key = guardPrefix + route;
      if (!sessionStorage.getItem(key)?.startsWith(surfaceOwnerPrefix)) sessionStorage.removeItem(key);
    } catch { /* Storage may be unavailable. */ }
  }, [route]);
  return null;
}

/**
 * A deferred surface's chunk that did not load (deferredSurface.ts), naming the surface. The route boundary reloads the
 * page once and records the surface as the owner of the route's guard, so only that surface rendering clears it: content
 * beside it that rendered (the route's other surfaces, a LazyRouteLoaded marker) never does, and a chunk that keeps
 * failing reloads the page once, then shows the route's error (P14-5 Gap 1).
 */
export class SurfaceChunkLoadError extends Error {
  readonly reloadGuard: string;
  constructor(reloadGuard: string, cause: Error) {
    super(cause.message, { cause });
    this.name = cause.name;
    this.reloadGuard = reloadGuard;
    if (cause.stack !== undefined) this.stack = cause.stack;
  }
}

/** The error a deferred surface hands its boundary: a chunk error names the surface, any other error stays as it was. */
export function surfaceLoadError(reloadGuard: string, error: unknown): unknown {
  return error instanceof Error && isChunkLoadError(error) ? new SurfaceChunkLoadError(reloadGuard, error) : error;
}

/** The surface rendered: clears every route guard it owns, so a later failure of its chunk reloads the page once again. */
export function clearSurfaceReloadGuard(reloadGuard: string): void {
  try {
    const owner = surfaceOwnerPrefix + reloadGuard;
    for (let i = sessionStorage.length - 1; i >= 0; i--) {
      const key = sessionStorage.key(i);
      if (key?.startsWith(guardPrefix) && sessionStorage.getItem(key) === owner) sessionStorage.removeItem(key);
    }
  } catch { /* Storage may be unavailable. */ }
}

interface RootErrorBoundaryState {
  readonly error: Error | null;
  readonly componentStack: string;
  readonly copyStatus: "idle" | "copied" | "failed";
  readonly previousRoute: string | undefined;
}

function safeTranslate(key: WebTranslationKey, fallback: string): string {
  try {
    return webT(key);
  } catch {
    return fallback;
  }
}

function formatErrorDetails(error: Error, componentStack: string): string {
  const lines: string[] = [
    `${error.name || "Error"}: ${error.message || "Unexpected application error"}`,
  ];
  if (error.stack) {
    lines.push("", "Stack:", error.stack.slice(0, 2000));
  }
  const trimmedComponentStack = componentStack.trim();
  if (trimmedComponentStack) {
    lines.push("", "Component stack:", trimmedComponentStack.slice(0, 1200));
  }
  return lines.join("\n");
}

export class RootErrorBoundary extends Component<RootErrorBoundaryProps, RootErrorBoundaryState> {
  override state: RootErrorBoundaryState = {
    error: null,
    componentStack: "",
    copyStatus: "idle",
    previousRoute: this.props.route,
  };

  static getDerivedStateFromProps(props: RootErrorBoundaryProps, state: RootErrorBoundaryState): Partial<RootErrorBoundaryState> | null {
    if (props.route === state.previousRoute) return null;
    return state.error
      ? { previousRoute: props.route, error: null, componentStack: "", copyStatus: "idle" }
      : { previousRoute: props.route };
  }

  static getDerivedStateFromError(error: unknown): Partial<RootErrorBoundaryState> {
    return {
      error: error instanceof Error ? error : new Error(String(error)),
      copyStatus: "idle",
    };
  }

  override componentDidCatch(error: Error, info: ErrorInfo): void {
    this.setState({ componentStack: info.componentStack ?? "" });
    if (this.props.route && isChunkLoadError(error)) {
      const owner = error instanceof SurfaceChunkLoadError ? surfaceOwnerPrefix + error.reloadGuard : lazyOwner;
      reloadChunkOnce(this.props.route, this.handleReload, owner);
    }
  }

  private handleReload = (): void => {
    if (this.props.onReload) {
      this.props.onReload();
      return;
    }
    if (typeof window !== "undefined" && typeof window.location?.reload === "function") {
      window.location.reload();
    }
  };

  private handleReset = (): void => {
    this.setState({ error: null, componentStack: "", copyStatus: "idle" });
  };

  private handleCopyDetails = (): void => {
    const { error, componentStack } = this.state;
    if (!error) return;
    const text = formatErrorDetails(error, componentStack);
    const clipboard = typeof navigator !== "undefined" ? navigator.clipboard : undefined;
    if (!clipboard || typeof clipboard.writeText !== "function") {
      this.setState({ copyStatus: "failed" });
      return;
    }
    void clipboard.writeText(text).then(
      () => this.setState({ copyStatus: "copied" }),
      () => this.setState({ copyStatus: "failed" }),
    );
  };

  override render(): ReactNode {
    const { error, componentStack, copyStatus } = this.state;
    if (!error) {
      return this.props.children;
    }

    if (isChunkLoadError(error) && this.props.route) {
      return <div role="alert" style={{ display: "flex", flexDirection: "column", alignItems: "flex-start", gap: 12, padding: 24, color: "var(--goat2-muted, #5D5D5D)", fontFamily: 'var(--font-sans, "SF Pro", system-ui, sans-serif)', fontSize: 13 }}>
        <p style={{ margin: 0 }}>{safeTranslate("app.chunkLoadFailed", "This page could not be loaded.")}</p>
        <button type="button" className="goat2-btn" onClick={this.handleReload} style={{ backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)", border: "1px solid var(--goat2-input-border, #D8DADF)", borderRadius: "calc(var(--radius-control) - 2px)", color: "var(--goat2-ink, #111215)", cursor: "pointer", fontSize: 13, fontWeight: 500, padding: "7px 14px" }}>{safeTranslate("app.reload", "Reload")}</button>
      </div>;
    }

    const heading = safeTranslate("app.errorBoundary.title", "Something went wrong");
    const description = safeTranslate(
      "app.errorBoundary.description",
      "GOAT encountered an unexpected error while rendering this view. Reload the app or try recovering without losing your saved workspace.",
    );
    const reloadLabel = safeTranslate("app.errorBoundary.reload", "Reload app");
    const tryAgainLabel = safeTranslate("app.errorBoundary.tryAgain", "Try again");
    const copyLabel =
      copyStatus === "copied"
        ? safeTranslate("app.errorBoundary.copied", "Copied details")
        : copyStatus === "failed"
          ? safeTranslate("app.errorBoundary.copyFailed", "Clipboard unavailable")
          : safeTranslate("app.errorBoundary.copyDetails", "Copy error details");
    const detailsSummary = safeTranslate("app.errorBoundary.detailsSummary", "Error details");
    const detailsText = formatErrorDetails(error, componentStack);

    return (
      <div
        role="alert"
        aria-live="assertive"
        data-root-error-boundary=""
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-bg, #FFFFFF)",
          boxSizing: "border-box",
          color: "var(--goat2-ink, #0D0D0D)",
          display: "flex",
          fontFamily:
            'var(--font-sans, -apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif)',
          justifyContent: "center",
          minHeight: this.props.route ? "100%" : "100vh",
          padding: 24,
          width: "100%",
        }}
      >
        <div
          style={{
            backgroundColor: "var(--goat2-surface, #FFFFFF)",
            border: "1px solid var(--goat2-border-strong, #DADADA)",
            borderRadius: "var(--radius-row)",
            boxSizing: "border-box",
            maxWidth: 520,
            padding: 24,
            width: "100%",
          }}
        >
          <h1
            style={{
              fontSize: 18,
              fontWeight: 600,
              lineHeight: "24px",
              margin: "0 0 8px",
            }}
          >
            {heading}
          </h1>
          <p
            style={{
              color: "var(--goat2-muted, #5D5D5D)",
              fontSize: 13,
              lineHeight: "20px",
              margin: "0 0 16px",
            }}
          >
            {description}
          </p>
          <div
            style={{
              display: "flex",
              flexWrap: "wrap",
              gap: 8,
              marginBottom: 16,
            }}
          >
            <button
              type="button"
              data-error-boundary-reload=""
              onClick={this.handleReload}
              style={{
                backgroundColor: "var(--goat2-ink, #0D0D0D)",
                border: "1px solid transparent",
                borderRadius: "calc(var(--radius-control) - 2px)",
                color: "var(--goat2-bg, #FFFFFF)",
                cursor: "pointer",
                fontSize: 13,
                fontWeight: 500,
                padding: "8px 14px",
              }}
            >
              {reloadLabel}
            </button>
            <button
              type="button"
              data-error-boundary-retry=""
              onClick={this.handleReset}
              style={{
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                border: "1px solid var(--goat2-border-strong, #DADADA)",
                borderRadius: "calc(var(--radius-control) - 2px)",
                color: "var(--goat2-ink, #0D0D0D)",
                cursor: "pointer",
                fontSize: 13,
                fontWeight: 500,
                padding: "8px 14px",
              }}
            >
              {tryAgainLabel}
            </button>
            <button
              type="button"
              data-error-boundary-copy=""
              onClick={this.handleCopyDetails}
              style={{
                backgroundColor: "transparent",
                border: "1px solid var(--goat2-border-strong, #DADADA)",
                borderRadius: "calc(var(--radius-control) - 2px)",
                color: "var(--goat2-ink, #0D0D0D)",
                cursor: "pointer",
                fontSize: 13,
                fontWeight: 500,
                padding: "8px 14px",
              }}
            >
              {copyLabel}
            </button>
          </div>
          <details
            style={{
              backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #F7F7F8))",
              border: "1px solid var(--goat2-border, #ECECEC)",
              borderRadius: "calc(var(--radius-control) - 2px)",
              padding: "8px 12px",
            }}
          >
            <summary
              style={{
                color: "var(--goat2-muted, #5D5D5D)",
                cursor: "pointer",
                fontSize: 12,
                fontWeight: 500,
              }}
            >
              {detailsSummary}
            </summary>
            <pre
              data-error-boundary-details=""
              style={{
                backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #F7F7F8))",
                borderRadius: "var(--radius-mark)",
                color: "var(--goat2-ink, #0D0D0D)",
                fontFamily:
                  'var(--font-mono, "SF Mono", "SFMono-Regular", Menlo, Consolas, monospace)',
                fontSize: 12,
                lineHeight: "16px",
                margin: "8px 0 0",
                maxHeight: 180,
                overflow: "auto",
                padding: "8px 10px",
                whiteSpace: "pre-wrap",
                wordBreak: "break-word",
              }}
            >
              {detailsText}
            </pre>
          </details>
        </div>
      </div>
    );
  }
}
