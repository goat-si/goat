// In-app "Report a problem" modal (no GitHub account required).
// Calls `POST /diagnostics/problem-report` on the authenticated local host for double-scrubbed
// diagnostics, thread outline, and opt-in redacted transcript; offline/demo fallback NEVER
// attaches raw local transcripts.
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../i18n/groups/help.ts";
import { useId, useRef, useState } from "react";
import {
  buildOfflineProblemReport,
  fetchProblemReport,
  type ProblemReportBundle,
  type ProblemReportCategory,
} from "@goat2/client";
import {
  BugIcon,
  CheckIcon,
  CopyIcon,
  DownloadIcon,
  FileTextIcon,
  ShieldIcon,
  XIcon,
} from "./helpIcons.tsx";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { useWebLocale, useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { closeHelpDialogs } from "./helpDialogsStore.ts";

const CATEGORIES: ReadonlyArray<{
  readonly id: ProblemReportCategory;
  readonly labelKey: WebTranslationKey;
}> = [
  { id: "broken", labelKey: "help.report.category.broken" },
  { id: "confusing", labelKey: "help.report.category.confusing" },
  { id: "missing_feature", labelKey: "help.report.category.missingFeature" },
  { id: "wrong_docs", labelKey: "help.report.category.wrongDocs" },
  { id: "other", labelKey: "help.report.category.other" },
];

function triggerDownload(filename: string, content: string, mimeType: string): void {
  const blob = new Blob([content], { type: mimeType });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  URL.revokeObjectURL(url);
}

export interface ReportProblemDialogProps {
  readonly open: boolean;
  readonly activeThreadId: string | null;
  readonly build: string | null;
}

export function ReportProblemDialog({
  open,
  activeThreadId,
  build,
}: ReportProblemDialogProps) {
  const tr = useWebT();
  const locale = useWebLocale();
  const summaryId = useId();

  const [category, setCategory] = useState<ProblemReportCategory>("broken");
  const [summary, setSummary] = useState("");
  const [includeDiagnostics, setIncludeDiagnostics] = useState(true);
  const [includeThreadOutline, setIncludeThreadOutline] = useState(true);
  const [includeRedactedTranscript, setIncludeRedactedTranscript] = useState(false);

  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [bundle, setBundle] = useState<ProblemReportBundle | null>(null);
  const [bundleStale, setBundleStale] = useState(false);
  const [previewOpen, setPreviewOpen] = useState(false);
  const [previewFormat, setPreviewFormat] = useState<"markdown" | "json">("markdown");
  const [copied, setCopied] = useState(false);
  const [summaryFocused, setSummaryFocused] = useState(false);
  const reqSeqRef = useRef(0);
  const refreshTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  if (!open) return null;

  const hasThread = Boolean(activeThreadId && activeThreadId.trim().length > 0);

  interface ReportFormState {
    readonly category: ProblemReportCategory;
    readonly summary: string;
    readonly includeDiagnostics: boolean;
    readonly includeThreadOutline: boolean;
    readonly includeRedactedTranscript: boolean;
  }

  const buildRequest = (overrides?: Partial<ReportFormState>) => {
    const nextCategory = overrides?.category ?? category;
    const nextSummary = overrides?.summary ?? summary;
    const nextDiagnostics = overrides?.includeDiagnostics ?? includeDiagnostics;
    const nextOutline = overrides?.includeThreadOutline ?? includeThreadOutline;
    const nextTranscript = overrides?.includeRedactedTranscript ?? includeRedactedTranscript;
    return {
      category: nextCategory,
      summary: nextSummary,
      ...(hasThread ? { threadId: activeThreadId } : {}),
      includeDiagnostics: nextDiagnostics,
      includeThreadOutline: hasThread && nextOutline,
      includeRedactedTranscript: hasThread && nextTranscript,
    };
  };

  const generateBundle = async (
    overrides?: Partial<ReportFormState>,
  ): Promise<ProblemReportBundle | null> => {
    if (refreshTimerRef.current !== null) {
      clearTimeout(refreshTimerRef.current);
      refreshTimerRef.current = null;
    }
    const seq = ++reqSeqRef.current;
    const req = buildRequest(overrides);
    const base = hostHttpBase();
    const token = hostAuthToken();
    setError(null);
    setCopied(false);
    if (base && token) {
      setBusy(true);
      const res = await fetchProblemReport(base, token, req, (url, init) => fetch(url, init));
      if (seq !== reqSeqRef.current) return null;
      setBusy(false);
      if (res.ok) {
        setBundle(res.bundle);
        setBundleStale(false);
        return res.bundle;
      }
      setError(res.error);
      return null;
    }
    const fallback = buildOfflineProblemReport(req, { build, locale });
    setBusy(false);
    setBundle(fallback);
    setBundleStale(false);
    return fallback;
  };

  const syncAfterChange = (overrides: Partial<ReportFormState>, debounceText = false) => {
    setCopied(false);
    setError(null);
    if (!previewOpen) {
      if (bundle) setBundleStale(true);
      return;
    }
    const base = hostHttpBase();
    const token = hostAuthToken();
    if (!base || !token) {
      void generateBundle(overrides);
      return;
    }
    setBundleStale(true);
    if (refreshTimerRef.current !== null) {
      clearTimeout(refreshTimerRef.current);
      refreshTimerRef.current = null;
    }
    if (debounceText) {
      refreshTimerRef.current = setTimeout(() => {
        refreshTimerRef.current = null;
        void generateBundle(overrides);
      }, 200);
    } else {
      void generateBundle(overrides);
    }
  };

  const ensureFreshBundle = async (): Promise<ProblemReportBundle | null> => {
    if (bundle && !bundleStale) return bundle;
    return generateBundle();
  };

  const handleCopyMarkdown = async () => {
    const fresh = await ensureFreshBundle();
    if (!fresh) return;
    try {
      await navigator.clipboard.writeText(fresh.markdownSummary);
      setCopied(true);
    } catch {
      setError(tr("help.report.copyFailed"));
    }
  };

  const handleDownloadMarkdown = async () => {
    const fresh = await ensureFreshBundle();
    if (!fresh) return;
    triggerDownload(
      `goat-problem-report-${fresh.reportId.toLowerCase()}.md`,
      fresh.markdownSummary,
      "text/markdown;charset=utf-8",
    );
  };

  const handleDownloadJson = async () => {
    const fresh = await ensureFreshBundle();
    if (!fresh) return;
    triggerDownload(
      `goat-problem-report-${fresh.reportId.toLowerCase()}.json`,
      JSON.stringify(fresh, null, 2),
      "application/json;charset=utf-8",
    );
  };

  const handleTogglePreview = async () => {
    if (!previewOpen) {
      const fresh = await ensureFreshBundle();
      if (fresh) setPreviewOpen(true);
      return;
    }
    setPreviewOpen(false);
  };

  return (
    <div
      data-report-problem-dialog=""
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 55,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: "rgba(0, 0, 0, 0.36)",
        padding: 16,
      }}
      onClick={(e) => {
        if (e.target === e.currentTarget) closeHelpDialogs();
      }}
      onKeyDown={(e) => {
        if (isImeComposingEvent(e)) return;
        if (e.key === "Escape") closeHelpDialogs();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={tr("help.report.dialogTitle")}
        style={{
          width: 620,
          maxWidth: "calc(100vw - 32px)",
          maxHeight: "calc(100vh - 48px)",
          display: "flex",
          flexDirection: "column",
          borderRadius: 16,
          backgroundColor: "var(--surface-popover)",
          border: "1px solid var(--border-bevel-inner)",
          boxShadow: "0 20px 60px rgba(0, 0, 0, 0.24)",
          overflow: "hidden",
          color: "var(--fg-primary)",
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            padding: "16px 20px",
            borderBottom: "1px solid var(--border-subtle)",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0 }}>
            <BugIcon style={{ width: 18, height: 18, color: "var(--fg-muted)", flexShrink: 0 }} />
            <div style={{ minWidth: 0 }}>
              <h2 style={{ margin: 0, fontSize: 15, fontWeight: 600, lineHeight: "20px", color: "var(--fg-primary)" }}>
                {tr("help.report.dialogTitle")}
              </h2>
              <p style={{ margin: 0, fontSize: 12, lineHeight: "16px", color: "var(--fg-muted)" }}>
                {tr("help.report.dialogSubtitle")}
              </p>
            </div>
          </div>
          <button
            type="button"
            data-report-problem-close=""
            aria-label={tr("help.common.close")}
            onClick={closeHelpDialogs}
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              width: 28,
              height: 28,
              borderRadius: 8,
              border: "none",
              background: "transparent",
              color: "var(--fg-muted)",
              cursor: "pointer",
            }}
          >
            <XIcon style={{ width: 16, height: 16 }} />
          </button>
        </div>

        <div
          style={{
            flex: 1,
            overflowY: "auto",
            padding: "16px 20px",
            display: "flex",
            flexDirection: "column",
            gap: 14,
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <span style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-muted)" }}>
              {tr("help.report.categoryLabel")}
            </span>
            <div role="radiogroup" aria-label={tr("help.report.categoryLabel")} style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
              {CATEGORIES.map((item) => {
                const selected = category === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    data-report-category={item.id}
                    onClick={() => {
                      setCategory(item.id);
                      syncAfterChange({ category: item.id });
                    }}
                    style={{
                      height: 30,
                      paddingInline: 11,
                      borderRadius: 8,
                      border: selected
                        ? "1px solid var(--fg-primary)"
                        : "1px solid var(--border-bevel-inner)",
                      backgroundColor: selected ? "var(--fg-primary)" : "transparent",
                      color: selected ? "var(--fg-on-primary)" : "var(--fg-secondary)",
                      fontSize: 12.5,
                      fontWeight: selected ? 500 : 400,
                      cursor: "pointer",
                    }}
                  >
                    {tr(item.labelKey)}
                  </button>
                );
              })}
            </div>
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <label htmlFor={summaryId} style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-muted)" }}>
              {tr("help.report.summaryLabel")}
            </label>
            <textarea
              id={summaryId}
              data-report-summary=""
              rows={4}
              maxLength={8192}
              value={summary}
              placeholder={tr("help.report.summaryPlaceholder")}
              onFocus={() => setSummaryFocused(true)}
              onBlur={() => setSummaryFocused(false)}
              onChange={(e) => {
                const next = e.target.value;
                setSummary(next);
                syncAfterChange({ summary: next }, true);
              }}
              style={{
                width: "100%",
                boxSizing: "border-box",
                resize: "vertical",
                minHeight: 88,
                padding: "10px 12px",
                borderRadius: 10,
                border: `1px solid ${summaryFocused ? "var(--fg-muted)" : "var(--border-bevel-inner)"}`,
                boxShadow: summaryFocused ? "0 0 0 1px var(--fg-muted)" : "none",
                outline: "none",
                backgroundColor: "var(--surface-bevel-inner)",
                color: "var(--fg-primary)",
                fontSize: 13,
                lineHeight: "19px",
                fontFamily: "var(--font-sans)",
              }}
            />
          </div>

          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 10,
              padding: "12px 14px",
              borderRadius: 10,
              backgroundColor: "var(--surface-code-well)",
              border: "1px solid var(--border-subtle)",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12, fontWeight: 500, color: "var(--fg-primary)" }}>
              <ShieldIcon style={{ width: 14, height: 14, color: "var(--fg-muted)" }} />
              <span>{tr("help.report.privacyHeading")}</span>
            </div>

            <label style={{ display: "flex", alignItems: "flex-start", gap: 8, cursor: "pointer", fontSize: 13 }}>
              <input
                type="checkbox"
                data-report-toggle="diagnostics"
                checked={includeDiagnostics}
                onChange={(e) => {
                  const next = e.target.checked;
                  setIncludeDiagnostics(next);
                  syncAfterChange({ includeDiagnostics: next });
                }}
                style={{ marginTop: 3, accentColor: "var(--fg-primary)" }}
              />
              <span>
                <span style={{ display: "block", fontWeight: 500, color: "var(--fg-primary)" }}>
                  {tr("help.report.includeDiagnosticsTitle")}
                </span>
                <span style={{ display: "block", fontSize: 12, color: "var(--fg-muted)" }}>
                  {tr("help.report.includeDiagnosticsDesc")}
                </span>
              </span>
            </label>

            <label
              style={{
                display: "flex",
                alignItems: "flex-start",
                gap: 8,
                cursor: hasThread ? "pointer" : "default",
                opacity: hasThread ? 1 : 0.55,
                fontSize: 13,
              }}
            >
              <input
                type="checkbox"
                data-report-toggle="outline"
                disabled={!hasThread}
                checked={hasThread && includeThreadOutline}
                onChange={(e) => {
                  const next = e.target.checked;
                  setIncludeThreadOutline(next);
                  syncAfterChange({ includeThreadOutline: next });
                }}
                style={{ marginTop: 3, accentColor: "var(--fg-primary)" }}
              />
              <span>
                <span style={{ display: "block", fontWeight: 500, color: "var(--fg-primary)" }}>
                  {tr("help.report.includeOutlineTitle")}
                </span>
                <span style={{ display: "block", fontSize: 12, color: "var(--fg-muted)" }}>
                  {hasThread
                    ? tr("help.report.includeOutlineDesc")
                    : tr("help.report.noActiveThread")}
                </span>
              </span>
            </label>

            <label
              style={{
                display: "flex",
                alignItems: "flex-start",
                gap: 8,
                cursor: hasThread ? "pointer" : "default",
                opacity: hasThread ? 1 : 0.55,
                fontSize: 13,
              }}
            >
              <input
                type="checkbox"
                data-report-toggle="transcript"
                disabled={!hasThread}
                checked={hasThread && includeRedactedTranscript}
                onChange={(e) => {
                  const next = e.target.checked;
                  setIncludeRedactedTranscript(next);
                  syncAfterChange({ includeRedactedTranscript: next });
                }}
                style={{ marginTop: 3, accentColor: "var(--fg-primary)" }}
              />
              <span>
                <span style={{ display: "block", fontWeight: 500, color: "var(--fg-primary)" }}>
                  {tr("help.report.includeTranscriptTitle")}
                </span>
                <span style={{ display: "block", fontSize: 12, color: "var(--fg-muted)" }}>
                  {hasThread
                    ? tr("help.report.includeTranscriptDesc")
                    : tr("help.report.noActiveThread")}
                </span>
              </span>
            </label>
          </div>

          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              data-report-preview-toggle=""
              disabled={busy}
              onClick={() => void handleTogglePreview()}
              style={{
                height: 30,
                paddingInline: 10,
                borderRadius: 8,
                border: "1px solid var(--border-bevel-inner)",
                backgroundColor: "transparent",
                color: "var(--fg-secondary)",
                fontSize: 12.5,
                cursor: busy ? "default" : "pointer",
              }}
            >
              {busy
                ? tr("help.report.building")
                : previewOpen
                  ? tr("help.report.hidePreview")
                  : tr("help.report.inspectBundle")}
            </button>

            {bundle ? (
              <span
                data-report-redaction-badge=""
                style={{ fontSize: 12, color: "var(--fg-muted)", fontVariantNumeric: "tabular-nums" }}
              >
                {bundle.offlineFallback
                  ? tr("help.report.offlineNotice")
                  : tr("help.report.redactedCount", {
                      count: bundle.redactionSummary.totalRedactions,
                    })}
              </span>
            ) : null}
          </div>

          {error ? (
            <p role="alert" data-report-error="" style={{ margin: 0, fontSize: 12.5, color: "var(--signal-danger-text)" }}>
              {error}
            </p>
          ) : null}

          {previewOpen && bundle ? (
            <div
              data-report-preview=""
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 8,
                padding: 10,
                borderRadius: 10,
                backgroundColor: "var(--surface-code-well)",
                border: "1px solid var(--border-subtle)",
              }}
            >
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                <div style={{ display: "inline-flex", gap: 4 }}>
                  {(["markdown", "json"] as const).map((fmt) => {
                    const active = previewFormat === fmt;
                    return (
                      <button
                        key={fmt}
                        type="button"
                        data-report-preview-format={fmt}
                        onClick={() => setPreviewFormat(fmt)}
                        style={{
                          height: 24,
                          paddingInline: 8,
                          borderRadius: 6,
                          border: active
                            ? "1px solid var(--border-bevel-inner)"
                            : "1px solid transparent",
                          backgroundColor: active ? "var(--surface-bevel-inner)" : "transparent",
                          color: active ? "var(--fg-primary)" : "var(--fg-muted)",
                          fontSize: 12,
                          fontWeight: active ? 500 : 400,
                          cursor: "pointer",
                        }}
                      >
                        {fmt === "markdown"
                          ? tr("help.report.formatMarkdown")
                          : tr("help.report.formatJson")}
                      </button>
                    );
                  })}
                </div>
                <span style={{ fontSize: 12, color: "var(--fg-muted)", fontFamily: "var(--font-mono)" }}>
                  {bundle.reportId}
                </span>
              </div>
              <pre
                style={{
                  margin: 0,
                  maxHeight: 220,
                  overflow: "auto",
                  fontFamily: "var(--font-mono)",
                  fontSize: 12,
                  lineHeight: "17px",
                  whiteSpace: "pre-wrap",
                  color: "var(--fg-secondary)",
                }}
              >
                {previewFormat === "markdown"
                  ? bundle.markdownSummary
                  : JSON.stringify(bundle, null, 2)}
              </pre>
            </div>
          ) : null}
        </div>

        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            flexWrap: "wrap",
            padding: "12px 20px",
            borderTop: "1px solid var(--border-subtle)",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <button
              type="button"
              data-report-download-md=""
              disabled={busy}
              onClick={() => void handleDownloadMarkdown()}
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 6,
                height: 32,
                paddingInline: 11,
                borderRadius: 8,
                border: "1px solid var(--border-bevel-inner)",
                backgroundColor: "transparent",
                color: "var(--fg-primary)",
                fontSize: 12.5,
                cursor: busy ? "default" : "pointer",
              }}
            >
              <FileTextIcon style={{ width: 14, height: 14 }} />
              <span>{tr("help.report.downloadMd")}</span>
            </button>

            <button
              type="button"
              data-report-download-json=""
              disabled={busy}
              onClick={() => void handleDownloadJson()}
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 6,
                height: 32,
                paddingInline: 11,
                borderRadius: 8,
                border: "1px solid var(--border-bevel-inner)",
                backgroundColor: "transparent",
                color: "var(--fg-primary)",
                fontSize: 12.5,
                cursor: busy ? "default" : "pointer",
              }}
            >
              <DownloadIcon style={{ width: 14, height: 14 }} />
              <span>{tr("help.report.downloadJson")}</span>
            </button>
          </div>

          <button
            type="button"
            data-report-copy-md=""
            disabled={busy}
            onClick={() => void handleCopyMarkdown()}
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              height: 32,
              paddingInline: 14,
              borderRadius: 8,
              border: "1px solid var(--fg-primary)",
              backgroundColor: "var(--fg-primary)",
              color: "var(--fg-on-primary)",
              fontSize: 13,
              fontWeight: 500,
              cursor: busy ? "default" : "pointer",
            }}
          >
            {copied ? (
              <CheckIcon style={{ width: 14, height: 14 }} />
            ) : (
              <CopyIcon style={{ width: 14, height: 14 }} />
            )}
            <span>{copied ? tr("help.report.copied") : tr("help.report.copyMd")}</span>
          </button>
        </div>
      </div>
    </div>
  );
}
