import { useWebT, webT } from "../i18n/index.ts";
// Full-script approval context card for GOAT 2 Universal Code Mode (`goat_run`, D-2026-12-01-R §9.5 #3).
// Primary focus is ALWAYS the single blocked call and its effective arguments; the redacted full script is
// collapsed by default and fetched on demand from the host's ephemeral blob endpoint.
import { useState } from "react";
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

const FONT = '"SF Pro", system-ui, sans-serif';
const MONO = 'ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace';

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
        padding: 10,
        borderRadius: 10,
        backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)",
        border: "1px solid var(--goat2-border, #ECECEE)",
        fontFamily: FONT,
        color: "var(--goat2-ink, #0D0D0D)",
      }}
    >
      {/* Primary content: blocked call identity + step/line badges */}
      <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
        <code
          data-code-cell-blocked-path=""
          style={{
            fontFamily: MONO,
            fontSize: 12,
            fontWeight: 600,
            color: "var(--goat2-ink, #0D0D0D)",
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
            borderRadius: 99,
            fontSize: 11,
            fontWeight: 500,
            backgroundColor: "var(--goat2-surface-muted, #EDEDEE)",
            color: "var(--goat2-muted, #5D5D5D)",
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
              borderRadius: 99,
              fontSize: 11,
              fontWeight: 500,
              backgroundColor: "var(--goat2-surface-muted, #EDEDEE)",
              color: "var(--goat2-muted, #5D5D5D)",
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
                fontSize: 11,
                fontWeight: 500,
                lineHeight: "15px",
                color: "var(--goat2-muted, #5D5D5D)",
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
                  borderRadius: 99,
                  fontSize: 10,
                  fontWeight: 500,
                  backgroundColor: "var(--goat2-banner-info-bg, #FFF7E6)",
                  color: "var(--goat2-status-warn, #C27A0E)",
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
              borderRadius: 8,
              backgroundColor: "var(--goat2-bg, #FFFFFF)",
              border: "1px solid var(--goat2-border, #ECECEE)",
              fontFamily: MONO,
              fontSize: 12,
              lineHeight: "17px",
              color: "var(--goat2-ink, #0D0D0D)",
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
          fontSize: 12,
          lineHeight: "16px",
          fontWeight: 500,
          color: "var(--goat2-status-warn, #C27A0E)",
        }}
      >
        {t("codeCell.approvalScope")}
      </div>

      {/* Compact summary of completed prior steps */}
      {completedSteps.length > 0 ? (
        <div
          data-code-cell-completed-steps=""
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 4,
            fontSize: 11,
            lineHeight: "15px",
            color: "var(--goat2-muted, #5D5D5D)",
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
                  borderRadius: 6,
                  backgroundColor: "var(--goat2-bg, #FFFFFF)",
                  border: "1px solid var(--goat2-border, #ECECEE)",
                  fontFamily: MONO,
                  fontSize: 11,
                }}
              >
                <span>#{step.stepIndex + 1}</span>
                <span>{step.path}</span>
                <span style={{ color: "var(--goat2-faint, #8F8F8F)" }}>({step.status})</span>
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
                paddingInline: 8,
                height: 24,
                borderRadius: 6,
                cursor: "pointer",
                fontSize: 12,
                fontWeight: 500,
                color: "var(--goat2-muted, #5D5D5D)",
                boxShadow: "var(--goat2-border-strong, #DFDFDF) 0px 0px 0px 1px inset",
                backgroundColor: "var(--goat2-bg, #FFFFFF)",
              }}
            >
              {t(state.expanded ? "codeCell.hideScript" : "codeCell.showScript")}
            </button>
          </div>
          {state.expanded ? (
            <div
              data-code-cell-script-panel=""
              style={{
                borderRadius: 8,
                backgroundColor: "var(--goat2-bg, #FFFFFF)",
                border: "1px solid var(--goat2-border, #ECECEE)",
                maxHeight: 240,
                overflow: "auto",
              }}
            >
              {state.loading ? (
                <div style={{ padding: 10, fontSize: 12, color: "var(--goat2-muted, #5D5D5D)" }}>
                  {t("codeCell.loadingScript")}
                </div>
              ) : state.unavailable ? (
                <div
                  data-code-cell-script-unavailable=""
                  style={{ padding: 10, fontSize: 12, color: "var(--goat2-muted, #5D5D5D)" }}
                >
                  {t("codeCell.scriptUnavailable")}
                </div>
              ) : state.error ? (
                <div
                  role="alert"
                  style={{ padding: 10, fontSize: 12, color: "var(--goat2-danger, #D83A3A)" }}
                >
                  {state.error}
                </div>
              ) : (
                <div
                  role="code"
                  aria-label={t("codeCell.fullScript")}
                  style={{
                    fontFamily: MONO,
                    fontSize: 11,
                    lineHeight: "17px",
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
                          paddingBlock: 1,
                          backgroundColor: isBlockedLine
                            ? "var(--goat2-banner-info-bg, #FFF7E6)"
                            : "transparent",
                          borderLeft: isBlockedLine
                            ? "2px solid var(--goat2-status-warn, #C27A0E)"
                            : "2px solid transparent",
                        }}
                      >
                        <span
                          aria-hidden="true"
                          style={{
                            minWidth: 28,
                            textAlign: "right",
                            userSelect: "none",
                            color: isBlockedLine
                              ? "var(--goat2-status-warn, #C27A0E)"
                              : "var(--goat2-faint, #8F8F8F)",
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
                            color: "var(--goat2-ink, #0D0D0D)",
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
