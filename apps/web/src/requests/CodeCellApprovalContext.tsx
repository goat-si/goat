import { useWebT, webT } from "../i18n/index.ts";
// Full-script approval context card for GOAT 2 Universal Code Mode (`goat_run`, D-2026-12-01-R §9.5 #3).
// Primary focus is ALWAYS the single blocked call and its effective arguments; the redacted full script is
// collapsed by default and fetched on demand from the host's ephemeral blob endpoint.
import { useState } from "react";
import { TriangleAlertIcon } from "../components/solar/index.tsx";
import { useLatestRef } from "../lib/useLatest.ts";
import type { CodeCellApprovalMeta } from "@goat2/contracts-rs";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { isHostedWeb } from "../hosted/hostedHttp.ts";
import { isHostedBrowserOrigin } from "../hosted/hostedRuntime.ts";

export type CodeCellScriptFetcher = (threadId: string, blobId: string) => Promise<string | null>;

export interface CodeCellApprovalContextProps {
  readonly threadId: string | null;
  readonly meta: CodeCellApprovalMeta;
  readonly fetchScript?: CodeCellScriptFetcher;
}

interface ScriptDisclosureState {
  readonly key: string;
  readonly expanded: boolean;
  readonly loading: boolean;
  readonly fetched: boolean;
  readonly script: string | null;
  readonly unavailable: boolean;
  readonly error: string | null;
}

const FONT = "var(--font-sans)";
const MONO = "var(--font-mono)";
const WARN_SURFACE = "color-mix(in srgb, var(--signal-warning) 12%, transparent)";
const WARN_BORDER = "color-mix(in srgb, var(--signal-warning) 28%, transparent)";

/** Fetch the ephemeral redacted script for an open code-cell approval; returns null on 404/410 (already cleared) or on hosted web without loopback host HTTP. */
export async function fetchCodeCellScript(threadId: string, blobId: string): Promise<string | null> {
  const httpBase = hostHttpBase();
  if (httpBase === null && (isHostedWeb() || isHostedBrowserOrigin())) {
    return null;
  }
  const base = httpBase ?? "";
  const url = `${base}/api/threads/${encodeURIComponent(threadId)}/code-cell-scripts/${encodeURIComponent(blobId)}`;
  const headers: Record<string, string> = { Accept: "application/json" };
  const token = hostAuthToken();
  if (token) headers.Authorization = `Bearer ${token}`;

  const response = await fetch(url, {
    method: "GET",
    headers,
    credentials: "same-origin",
    cache: "no-store",
  });
  if (response.status === 404 || response.status === 410) {
    return null;
  }
  if (!response.ok) {
    throw new Error(webT("codeCell.loadError", { status: response.status }));
  }
  const body = (await response.json()) as { script?: unknown } | null;
  return typeof body?.script === "string" ? body.script : null;
}

function isArgsSummaryTruncated(summary: string): boolean {
  const trimmed = summary.trimEnd();
  return trimmed.endsWith("… (truncated)") || trimmed.endsWith("... (truncated)");
}

function emptyState(key: string): ScriptDisclosureState {
  return {
    key,
    expanded: false,
    loading: false,
    fetched: false,
    script: null,
    unavailable: false,
    error: null,
  };
}

export function CodeCellApprovalContext({
  threadId,
  meta,
  fetchScript = fetchCodeCellScript,
}: CodeCellApprovalContextProps) {
  const t = useWebT();
  const currentKey = `${threadId ?? ""}:${meta.cellId}:${meta.scriptBlobId ?? ""}`;
  const activeKeyRef = useLatestRef(currentKey);

  const [rawState, setState] = useState<ScriptDisclosureState>(() => emptyState(currentKey));
  const state = rawState.key === currentKey ? rawState : emptyState(currentKey);

  const completedSteps = meta.completedSteps ?? [];
  const scriptBlobId = meta.scriptBlobId ?? null;
  const argsTruncated = meta.blockedArgsSummary ? isArgsSummaryTruncated(meta.blockedArgsSummary) : false;

  const onToggleScript = () => {
    if (!scriptBlobId) return;
    if (state.expanded) {
      setState({ ...state, expanded: false });
      return;
    }
    if (state.fetched || state.loading) {
      setState({ ...state, expanded: true });
      return;
    }
    if (!threadId) {
      setState({
        key: currentKey,
        expanded: true,
        loading: false,
        fetched: true,
        script: null,
        unavailable: true,
        error: null,
      });
      return;
    }

    const requestKey = currentKey;
    setState({
      key: requestKey,
      expanded: true,
      loading: true,
      fetched: false,
      script: null,
      unavailable: false,
      error: null,
    });

    void fetchScript(threadId, scriptBlobId).then(
      (script) => {
        if (activeKeyRef.current !== requestKey) return;
        setState((prev) => {
          const base = prev.key === requestKey ? prev : emptyState(requestKey);
          return {
            ...base,
            key: requestKey,
            loading: false,
            fetched: true,
            script,
            unavailable: script === null,
            error: null,
          };
        });
      },
      (err: unknown) => {
        if (activeKeyRef.current !== requestKey) return;
        const message = err instanceof Error && err.message ? err.message : t("codeCell.scriptUnavailable");
        setState((prev) => {
          const base = prev.key === requestKey ? prev : emptyState(requestKey);
          return {
            ...base,
            key: requestKey,
            loading: false,
            fetched: true,
            script: null,
            unavailable: false,
            error: message,
          };
        });
      },
    );
  };

  const scriptLines = state.script !== null ? state.script.split("\n") : [];

  return (
    <div
      data-code-cell-approval-context=""
      role="region"
      aria-label={t("codeCell.approvalDetails")}
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 8,
        padding: 12,
        borderRadius: "var(--radius-control)",
        backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle))",
        border: "var(--hairline-width, 1px) solid var(--border-subtle, var(--goat2-border))",
        fontFamily: FONT,
        color: "var(--fg-primary, var(--goat2-ink))",
      }}
    >
      {/* Primary content: blocked call identity + step/line badges */}
      <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
        <span
          aria-hidden="true"
          data-code-cell-warning-badge=""
          style={{
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            width: 20,
            height: 20,
            borderRadius: "var(--radius-mark)",
            backgroundColor: WARN_SURFACE,
            color: "var(--signal-warning)",
            flexShrink: 0,
          }}
        >
          <TriangleAlertIcon size={12} />
        </span>
        <code
          data-code-cell-blocked-path=""
          style={{
            fontFamily: MONO,
            fontSize: 12,
            fontWeight: 600,
            color: "var(--fg-primary, var(--goat2-ink))",
            overflowWrap: "anywhere",
          }}
        >
          {meta.blockedPath}
        </code>
        <span
          data-code-cell-step=""
          style={{
            display: "inline-flex",
            alignItems: "center",
            paddingInline: 6,
            paddingBlock: 1,
            borderRadius: "var(--radius-mark)",
            fontSize: 12,
            fontWeight: 500,
            backgroundColor: "var(--surface-bevel-outer, var(--goat2-surface-muted))",
            color: "var(--fg-muted, var(--goat2-muted))",
          }}
        >
          {t("codeCell.step", { number: meta.blockedStep + 1 })}
        </span>
        {meta.blockedLine != null ? (
          <span
            data-code-cell-line=""
            style={{
              display: "inline-flex",
              alignItems: "center",
              paddingInline: 6,
              paddingBlock: 1,
              borderRadius: "var(--radius-mark)",
              fontSize: 12,
              fontWeight: 500,
              backgroundColor: "var(--surface-bevel-outer, var(--goat2-surface-muted))",
              color: "var(--fg-muted, var(--goat2-muted))",
            }}
          >
            {t("codeCell.line", { number: meta.blockedLine })}
          </span>
        ) : null}
      </div>

      {/* Effective arguments */}
      {meta.blockedArgsSummary ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <span
              data-code-cell-args-label=""
              style={{
                fontSize: 12,
                fontWeight: 500,
                lineHeight: "16px",
                color: "var(--fg-muted, var(--goat2-muted))",
              }}
            >
              {t("codeCell.effectiveArguments")}
            </span>
            {argsTruncated ? (
              <span
                data-code-cell-args-truncated=""
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  paddingInline: 6,
                  paddingBlock: 1,
                  borderRadius: "var(--radius-mark)",
                  fontSize: 12,
                  fontWeight: 500,
                  backgroundColor: WARN_SURFACE,
                  color: "var(--signal-warning)",
                }}
              >
                {t("codeCell.truncated")}
              </span>
            ) : null}
          </div>
          <pre
            data-code-cell-args=""
            style={{
              margin: 0,
              padding: 8,
              borderRadius: "calc(var(--radius-control) - 2px)",
              backgroundColor: "var(--surface-well, var(--goat2-bg))",
              border: "var(--hairline-width, 1px) solid var(--border-subtle, var(--goat2-border))",
              fontFamily: MONO,
              fontSize: 12,
              lineHeight: "17px",
              color: "var(--fg-primary, var(--goat2-ink))",
              whiteSpace: "pre-wrap",
              overflowWrap: "anywhere",
              maxHeight: 160,
              overflow: "auto",
            }}
          >
            {meta.blockedArgsSummary}
          </pre>
        </div>
      ) : null}

      {/* Explicit single-call scope notice */}
      <div
        data-code-cell-scope-notice=""
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: 6,
          fontSize: 12,
          lineHeight: "16px",
          fontWeight: 500,
          color: "var(--signal-warning)",
        }}
      >
        <TriangleAlertIcon aria-hidden="true" size={13} style={{ flexShrink: 0 }} />
        <span>{t("codeCell.approvalScope")}</span>
      </div>

      {/* Compact summary of completed prior steps */}
      {completedSteps.length > 0 ? (
        <div
          data-code-cell-completed-steps=""
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 4,
            fontSize: 12,
            lineHeight: "16px",
            color: "var(--fg-muted, var(--goat2-muted))",
          }}
        >
          <span style={{ fontWeight: 500 }}>
            {t(completedSteps.length === 1 ? "codeCell.completedOne" : "codeCell.completedOther", { count: completedSteps.length })}
          </span>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
            {completedSteps.map((step) => (
              <span
                key={`${step.stepIndex}:${step.path}`}
                data-completed-step={step.stepIndex}
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 4,
                  paddingInline: 6,
                  paddingBlock: 2,
                  borderRadius: "var(--radius-mark)",
                  backgroundColor: "var(--surface-well, var(--goat2-bg))",
                  border: "var(--hairline-width, 1px) solid var(--border-subtle, var(--goat2-border))",
                  fontFamily: MONO,
                  fontSize: 12,
                }}
              >
                <span>#{step.stepIndex + 1}</span>
                <span>{step.path}</span>
                <span style={{ color: "var(--fg-faint, var(--goat2-faint))" }}>({step.status})</span>
              </span>
            ))}
          </div>
        </div>
      ) : null}

      {/* Collapsible full-script disclosure (collapsed by default) */}
      {scriptBlobId ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div>
            <button
              type="button"
              aria-expanded={state.expanded}
              data-code-cell-script-toggle=""
              onClick={onToggleScript}
              style={{
                all: "unset",
                boxSizing: "border-box",
                display: "inline-flex",
                alignItems: "center",
                gap: 4,
                paddingInline: 7,
                height: 24,
                border: "1px solid var(--control-border)",
                borderRadius: "calc(var(--radius-control) - 2px)",
                cursor: "pointer",
                fontSize: 12,
                fontWeight: 500,
                color: "var(--fg-muted, var(--goat2-muted))",
                backgroundColor: "var(--surface-row-hover)",
              }}
            >
              {t(state.expanded ? "codeCell.hideScript" : "codeCell.showScript")}
            </button>
          </div>
          {state.expanded ? (
            <div
              data-code-cell-script-panel=""
              style={{
                borderRadius: "calc(var(--radius-control) - 2px)",
                backgroundColor: "var(--surface-code-well, var(--goat2-bg))",
                border: "var(--hairline-width, 1px) solid var(--border-subtle, var(--goat2-border))",
                maxHeight: 240,
                overflow: "auto",
              }}
            >
              {state.loading ? (
                <div style={{ padding: 10, fontSize: 12, color: "var(--fg-muted, var(--goat2-muted))" }}>
                  {t("codeCell.loadingScript")}
                </div>
              ) : state.unavailable ? (
                <div
                  data-code-cell-script-unavailable=""
                  style={{ padding: 10, fontSize: 12, color: "var(--fg-muted, var(--goat2-muted))" }}
                >
                  {t("codeCell.scriptUnavailable")}
                </div>
              ) : state.error ? (
                <div
                  role="alert"
                  style={{ padding: 10, fontSize: 12, color: "var(--signal-danger, var(--goat2-danger))" }}
                >
                  {state.error}
                </div>
              ) : (
                <div
                  role="code"
                  aria-label={t("codeCell.fullScript")}
                  style={{
                    fontFamily: MONO,
                    fontSize: 12,
                    lineHeight: "18px",
                    paddingBlock: 6,
                  }}
                >
                  {scriptLines.map((lineText, idx) => {
                    const lineNumber = idx + 1;
                    const isBlockedLine = meta.blockedLine != null && lineNumber === meta.blockedLine;
                    return (
                      <div
                        key={lineNumber}
                        data-script-line={lineNumber}
                        data-blocked-line={isBlockedLine ? "true" : undefined}
                        style={{
                          display: "flex",
                          alignItems: "flex-start",
                          gap: 10,
                          paddingInline: 8,
                          paddingBlock: 2,
                          marginInline: 4,
                          borderRadius: "var(--radius-mark)",
                          backgroundColor: isBlockedLine ? WARN_SURFACE : "transparent",
                          border: isBlockedLine
                            ? `1px solid ${WARN_BORDER}`
                            : "1px solid transparent",
                        }}
                      >
                        <span
                          aria-hidden="true"
                          style={{
                            minWidth: 28,
                            textAlign: "right",
                            userSelect: "none",
                            color: isBlockedLine
                              ? "var(--signal-warning)"
                              : "var(--fg-faint, var(--goat2-faint))",
                            fontVariantNumeric: "tabular-nums",
                            flexShrink: 0,
                          }}
                        >
                          {lineNumber}
                        </span>
                        <span
                          style={{
                            whiteSpace: "pre-wrap",
                            overflowWrap: "anywhere",
                            color: "var(--fg-primary, var(--goat2-ink))",
                            flex: "1 1 0%",
                            minWidth: 0,
                          }}
                        >
                          {lineText.length > 0 ? lineText : " "}
                        </span>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
