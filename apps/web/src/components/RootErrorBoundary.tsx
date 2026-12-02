// Root React ErrorBoundary for GOAT 2 (UX-STATE-01): catches unexpected render crashes with
// clear recovery actions (Reload app, Try again, Copy error details) and self-contained neutral
// styling that remains legible even if CSS or theme variables fail to load.
import { Component, type ErrorInfo, type ReactNode } from "react";
import { t as webT, type WebTranslationKey } from "../i18n/index.ts";

export interface RootErrorBoundaryProps {
  readonly children?: ReactNode;
  readonly onReload?: () => void;
}

interface RootErrorBoundaryState {
  readonly error: Error | null;
  readonly componentStack: string;
  readonly copyStatus: "idle" | "copied" | "failed";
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
  };

  static getDerivedStateFromError(error: unknown): Partial<RootErrorBoundaryState> {
    return {
      error: error instanceof Error ? error : new Error(String(error)),
      copyStatus: "idle",
    };
  }

  override componentDidCatch(_error: Error, info: ErrorInfo): void {
    this.setState({ componentStack: info.componentStack ?? "" });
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
          minHeight: "100vh",
          padding: 24,
          width: "100%",
        }}
      >
        <div
          style={{
            backgroundColor: "var(--goat2-surface, #FFFFFF)",
            border: "1px solid var(--goat2-border-strong, #DADADA)",
            borderRadius: 12,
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
                borderRadius: 8,
                color: "var(--goat2-primary-ink, #FFFFFF)",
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
                borderRadius: 8,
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
                borderRadius: 8,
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
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              border: "1px solid var(--goat2-border, #ECECEC)",
              borderRadius: 8,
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
                color: "var(--goat2-ink, #0D0D0D)",
                fontFamily:
                  'var(--font-mono, "SF Mono", "SFMono-Regular", Menlo, Consolas, monospace)',
                fontSize: 11,
                lineHeight: "16px",
                margin: "8px 0 0",
                maxHeight: 180,
                overflow: "auto",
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
