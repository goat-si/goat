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
import { useEscapeLayer } from "../cua/useEscapeLayer.ts";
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
  const titleId = useId();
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
  const reqSeqRef = useRef(0);
  const refreshTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const radioGroupRef = useRef<HTMLDivElement | null>(null);

  useEscapeLayer({
    tier: "modalDialog",
    enabled: open,
    claims: () => true,
    onEscape: () => closeHelpDialogs(),
  });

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
      className="goat2-modal-backdrop"
      style={{ zIndex: 55 }}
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
        aria-labelledby={titleId}
        className="goat2-modal-dialog"
        style={{
          width: 620,
          maxWidth: "calc(100vw - 32px)",
          maxHeight: "calc(100vh - 48px)",
        }}
      >
        <div className="goat2-modal-header" style={{ alignItems: "center" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0 }}>
            <BugIcon aria-hidden="true" style={{ width: 18, height: 18, color: "var(--fg-muted)", flexShrink: 0 }} />
            <div style={{ minWidth: 0 }}>
              <h2 id={titleId} className="goat2-modal-title">
                {tr("help.report.dialogTitle")}
              </h2>
              <p className="goat2-modal-description" style={{ marginTop: 1, fontSize: 12 }}>
                {tr("help.report.dialogSubtitle")}
              </p>
            </div>
          </div>
          <button
            type="button"
            data-report-problem-close=""
            className="goat2-modal-close"
            aria-label={tr("help.common.close")}
            onClick={closeHelpDialogs}
          >
            <XIcon aria-hidden="true" style={{ width: 16, height: 16 }} />
          </button>
        </div>

        <div
          className="goat2-modal-body"
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 14,
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <span style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-muted)" }}>
              {tr("help.report.categoryLabel")}
            </span>
            <div ref={radioGroupRef} role="radiogroup" aria-label={tr("help.report.categoryLabel")} style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
              {CATEGORIES.map((item, idx) => {
                const selected = category === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    tabIndex={selected ? 0 : -1}
                    data-report-category={item.id}
                    className="goat2-modal-btn"
                    data-variant={selected ? "primary" : undefined}
                    onClick={() => {
                      setCategory(item.id);
                      syncAfterChange({ category: item.id });
                    }}
                    onKeyDown={(e) => {
                      if (isImeComposingEvent(e)) return;
                      let nextIdx = idx;
                      if (e.key === "ArrowRight" || e.key === "ArrowDown") nextIdx = (idx + 1) % CATEGORIES.length;
                      else if (e.key === "ArrowLeft" || e.key === "ArrowUp") nextIdx = (idx - 1 + CATEGORIES.length) % CATEGORIES.length;
                      else if (e.key === "Home") nextIdx = 0;
                      else if (e.key === "End") nextIdx = CATEGORIES.length - 1;
                      else return;
                      e.preventDefault();
                      const next = CATEGORIES[nextIdx];
                      if (next) {
                        setCategory(next.id);
                        syncAfterChange({ category: next.id });
                        radioGroupRef.current?.querySelector<HTMLButtonElement>(`[data-report-category="${next.id}"]`)?.focus();
                      }
                    }}
                    style={{
                      minHeight: 30,
                      padding: "4px 11px",
                      fontSize: 12.5,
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
              autoFocus
              data-report-summary=""
              className="goat2-modal-textarea"
              rows={4}
              maxLength={8192}
              value={summary}
              placeholder={tr("help.report.summaryPlaceholder")}
              onChange={(e) => {
                const next = e.target.value;
                setSummary(next);
                syncAfterChange({ summary: next }, true);
              }}
              style={{
                resize: "vertical",
                minHeight: 88,
                padding: "10px 12px",
                borderRadius: "var(--radius-control)",
                lineHeight: "19px",
              }}
            />
          </div>

          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 10,
              padding: "12px 14px",
              borderRadius: "var(--radius-control)",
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
              className="goat2-modal-btn"
              disabled={busy}
              onClick={() => void handleTogglePreview()}
              style={{ minHeight: 30, padding: "4px 10px", fontSize: 12.5 }}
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
            <p role="alert" data-report-error="" style={{ margin: 0, fontSize: 12.5, color: "var(--goat2-danger-text)" }}>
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
                borderRadius: "var(--radius-control)",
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
                          borderRadius: "var(--radius-mark)",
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

        <div className="goat2-modal-footer" style={{ justifyContent: "space-between" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <button
              type="button"
              data-report-download-md=""
              className="goat2-modal-btn"
              disabled={busy}
              onClick={() => void handleDownloadMarkdown()}
              style={{ fontSize: 12.5, padding: "5px 11px" }}
            >
              <FileTextIcon aria-hidden="true" style={{ width: 14, height: 14 }} />
              <span>{tr("help.report.downloadMd")}</span>
            </button>

            <button
              type="button"
              data-report-download-json=""
              className="goat2-modal-btn"
              disabled={busy}
              onClick={() => void handleDownloadJson()}
              style={{ fontSize: 12.5, padding: "5px 11px" }}
            >
              <DownloadIcon aria-hidden="true" style={{ width: 14, height: 14 }} />
              <span>{tr("help.report.downloadJson")}</span>
            </button>
          </div>

          <button
            type="button"
            data-report-copy-md=""
            className="goat2-modal-btn"
            data-variant="primary"
            disabled={busy}
            onClick={() => void handleCopyMarkdown()}
          >
            {copied ? (
              <CheckIcon aria-hidden="true" style={{ width: 14, height: 14 }} />
            ) : (
              <CopyIcon aria-hidden="true" style={{ width: 14, height: 14 }} />
            )}
            <span>{copied ? tr("help.report.copied") : tr("help.report.copyMd")}</span>
          </button>
        </div>
      </div>
    </div>
  );
}
