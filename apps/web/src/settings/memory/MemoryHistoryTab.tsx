import { HostErrorText } from "../../i18n/HostErrorText";
import { useState, type CSSProperties, type ReactNode } from "react";
import type {
  MemoryHistoryRun,
  MemoryHistoryRunFileDiff,
  MemoryHistoryRunKind,
  MemoryRevertResult,
} from "../../host/memory.ts";
import { useWebLocale, useWebT, type WebLocale, type WebTranslationKey } from "../../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import {
  formatRunFactsSummary,
  groupHistoryRunsByDay,
  parseUnifiedDiff,
  stripNoisyFrontmatterDiffLines,
  type UnifiedDiffRow,
} from "./memoryViewModel.ts";

export type MemoryHistoryFilter = "all" | "dreaming" | "extraction" | "edit" | "revert";

export interface MemoryHistoryTabProps {
  readonly runs: readonly MemoryHistoryRun[];
  readonly loading: boolean;
  readonly unavailable: boolean;
  readonly error: string | null;
  readonly filter: MemoryHistoryFilter;
  readonly revertingRunId: string | null;
  readonly lastRevertResult: MemoryRevertResult | null;
  readonly nowMs?: number | undefined;
  readonly onFilterChange: (next: MemoryHistoryFilter) => void;
  readonly onRevertRun: (runId: string) => void;
  readonly onDismissRevertNotice?: (() => void) | undefined;
  readonly onRetry?: (() => void) | undefined;
}

const FILTER_OPTIONS: ReadonlyArray<{
  readonly id: MemoryHistoryFilter;
  readonly labelKey: WebTranslationKey;
}> = [
  { id: "all", labelKey: "settings.memory.history.filterAll" },
  { id: "dreaming", labelKey: "settings.memory.history.filterDreaming" },
  { id: "extraction", labelKey: "settings.memory.history.filterExtraction" },
  { id: "edit", labelKey: "settings.memory.history.filterEdits" },
  { id: "revert", labelKey: "settings.memory.history.filterReverts" },
];

const MONO_FONT = "var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace)";
const CARD_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 12,
};
const PILL_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 999,
  padding: "1px 8px",
  whiteSpace: "nowrap",
};

function ChevronGlyph({ open }: { readonly open: boolean }) {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0, transform: open ? "rotate(90deg)" : undefined, transition: "transform 120ms ease" }}>
      <path d="m9 18 6-6-6-6" />
    </svg>
  );
}

function RevertGlyph() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M3 7v6h6" />
      <path d="M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13" />
    </svg>
  );
}

function CloseGlyph() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M18 6 6 18" />
      <path d="m6 6 12 12" />
    </svg>
  );
}

function ActionButton({
  children,
  onClick,
  disabled = false,
  danger = false,
  expanded,
  ariaLabel,
  dataAttrs,
}: {
  readonly children: ReactNode;
  readonly onClick: () => void;
  readonly disabled?: boolean | undefined;
  readonly danger?: boolean | undefined;
  readonly expanded?: boolean | undefined;
  readonly ariaLabel?: string | undefined;
  readonly dataAttrs?: Readonly<Record<string, string>> | undefined;
}) {
  const fg = danger ? "var(--goat2-danger, #D83A3A)" : INK;
  const borderColor = danger ? "var(--goat2-danger-border, #F2C9C9)" : "var(--goat2-border-strong, #DFDFDF)";
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      aria-label={ariaLabel}
      aria-expanded={expanded}
      {...dataAttrs}
      style={{
        all: "unset", boxSizing: "border-box", display: "inline-flex", alignItems: "center", gap: 6,
        height: 28, paddingInline: 10, borderRadius: 8, cursor: disabled ? "default" : "pointer",
        opacity: disabled ? 0.5 : 1, flexShrink: 0, color: fg, backgroundColor: "var(--goat2-surface, #FFFFFF)",
        boxShadow: `${borderColor} 0px 0px 0px 1px inset`, ...text(12, fg, 500), whiteSpace: "nowrap",
      }}
    >
      {children}
    </button>
  );
}

function matchesHistoryFilter(run: MemoryHistoryRun, filter: MemoryHistoryFilter): boolean {
  if (filter === "all") return true;
  if (filter === "edit") return run.kind === "edit" || run.kind === "remove";
  return run.kind === filter;
}

function runKindLabelKey(kind: MemoryHistoryRunKind): WebTranslationKey {
  switch (kind) {
    case "dreaming": return "settings.memory.history.filterDreaming";
    case "extraction": return "settings.memory.history.filterExtraction";
    case "edit": return "settings.memory.file.edit";
    case "remove": return "settings.memory.file.remove";
    case "revert": return "settings.memory.history.revert";
  }
}

/** Local clock time, matching the local day the run is grouped under. */
function formatRunClockTime(iso: string, locale: WebLocale): string {
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return iso;
  return new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" }).format(ms);
}

function diffRowStyle(kind: UnifiedDiffRow["kind"]): CSSProperties {
  if (kind === "add") return { backgroundColor: "color-mix(in srgb, var(--goat2-status-ready, #1F9D55) 10%, transparent)", color: INK };
  if (kind === "remove") return { backgroundColor: "color-mix(in srgb, var(--goat2-danger, #D83A3A) 10%, transparent)", color: INK };
  if (kind === "hunk" || kind === "meta") return { backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", color: FAINT };
  return { backgroundColor: "transparent", color: MUTED };
}

function diffWordChangedBg(kind: UnifiedDiffRow["kind"]): string | undefined {
  if (kind === "add") return "color-mix(in srgb, var(--goat2-status-ready, #1F9D55) 24%, transparent)";
  if (kind === "remove") return "color-mix(in srgb, var(--goat2-danger, #D83A3A) 24%, transparent)";
  return undefined;
}

function FileDiffCard({
  runId,
  file,
  showMeta,
  onToggleMeta,
}: {
  readonly runId: string;
  readonly file: MemoryHistoryRunFileDiff;
  readonly showMeta: boolean;
  readonly onToggleMeta: () => void;
}) {
  const webT = useWebT();
  const stripped = stripNoisyFrontmatterDiffLines(file.unifiedDiff);
  const rows = parseUnifiedDiff(showMeta ? file.unifiedDiff : stripped.filteredDiff);
  const addedAria = webT("settings.memory.history.addedLineAria");
  const removedAria = webT("settings.memory.history.removedLineAria");

  return (
    <div data-memory-diff-file={file.path} style={{ border: "1px solid var(--goat2-border, #ECECEC)", borderRadius: 8, overflow: "hidden", backgroundColor: "var(--goat2-surface, #FFFFFF)" }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap", padding: "7px 10px", backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", borderBottom: `1px solid ${LINE}` }}>
        <code style={{ fontFamily: MONO_FONT, fontSize: 12, fontWeight: 500, color: INK, overflowWrap: "anywhere" }}>{file.path}</code>
        {stripped.hiddenLineCount > 0 ? (
          <div style={{ display: "inline-flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            {!showMeta ? (
              <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>
                {webT("settings.memory.history.hiddenMeta", { count: stripped.hiddenLineCount })}
              </span>
            ) : null}
            <button
              type="button"
              data-memory-diff-meta-toggle={`${runId}:${file.path}`}
              onClick={onToggleMeta}
              style={{ all: "unset", boxSizing: "border-box", cursor: "pointer", padding: "2px 7px", borderRadius: 6, backgroundColor: "var(--goat2-surface, #FFFFFF)", border: "1px solid var(--goat2-border, #ECECEC)", ...text(12, MUTED, 500) }}
            >
              {showMeta ? webT("settings.memory.history.hideMeta") : webT("settings.memory.history.showMeta")}
            </button>
          </div>
        ) : null}
      </div>

      {rows.length === 0 ? (
        <div style={{ padding: "10px 12px", ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>
          {stripped.hiddenLineCount > 0
            ? webT("settings.memory.history.hiddenMeta", { count: stripped.hiddenLineCount })
            : webT("settings.memory.file.noHistory")}
        </div>
      ) : (
        <div style={{ overflowX: "auto", fontFamily: MONO_FONT, fontSize: 12, lineHeight: "19px" }}>
          {rows.map((row, rowIdx) => {
            const gutterColor = row.kind === "add" ? "var(--goat2-status-ready, #1F9D55)" : row.kind === "remove" ? "var(--goat2-danger, #D83A3A)" : FAINT;
            const changedBg = diffWordChangedBg(row.kind);
            const gutterAria = row.kind === "add" ? addedAria : row.kind === "remove" ? removedAria : undefined;
            return (
              <div key={`${file.path}-${rowIdx}`} data-memory-diff-row={row.kind} style={{ display: "grid", gridTemplateColumns: "28px minmax(0, 1fr)", ...diffRowStyle(row.kind) }}>
                <span
                  data-memory-diff-gutter={row.gutter}
                  style={{ userSelect: "none", textAlign: "center", fontWeight: 600, color: gutterColor, padding: "1px 4px", borderRight: `1px solid ${LINE}`, fontVariantNumeric: "tabular-nums" }}
                >
                  {gutterAria ? <span className="memory-sr-only">{gutterAria}</span> : null}
                  <span aria-hidden="true">{row.gutter}</span>
                </span>
                <span style={{ padding: "1px 10px", whiteSpace: "pre-wrap", wordBreak: "break-word" }}>
                  {row.spans.map((span, spanIdx) =>
                    span.changed && changedBg ? (
                      <span key={spanIdx} data-memory-diff-word-changed={row.kind} style={{ backgroundColor: changedBg, borderRadius: 3, paddingInline: 1 }}>
                        {span.text}
                      </span>
                    ) : (
                      <span key={spanIdx}>{span.text}</span>
                    ),
                  )}
                </span>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

function LoadingSkeleton() {
  const webT = useWebT();
  return (
    <div data-memory-history-loading="" aria-busy="true" aria-label={webT("settings.memory.history.loading")} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      {["58%", "46%", "52%"].map((width, index) => (
        <div key={index} style={{ ...CARD_STYLE, borderRadius: 10, padding: "14px 16px", display: "flex", flexDirection: "column", gap: 8 }}>
          <div style={{ height: 14, width, borderRadius: 4, backgroundColor: "var(--goat2-surface-muted, #F3F3F3)" }} />
          <div style={{ height: 11, width: "32%", borderRadius: 4, backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)" }} />
        </div>
      ))}
      <div style={text(12, MUTED)}>{webT("settings.memory.history.loading")}</div>
    </div>
  );
}

export function MemoryHistoryTab({
  runs,
  loading,
  unavailable,
  error,
  filter,
  revertingRunId,
  lastRevertResult,
  nowMs,
  onFilterChange,
  onRevertRun,
  onDismissRevertNotice,
  onRetry,
}: MemoryHistoryTabProps) {
  const webT = useWebT();
  const locale = useWebLocale();
  const [expandedRunIds, setExpandedRunIds] = useState<ReadonlySet<string>>(() => new Set());
  const [confirmRevertRunId, setConfirmRevertRunId] = useState<string | null>(null);
  const [showMetaKeys, setShowMetaKeys] = useState<ReadonlySet<string>>(() => new Set());

  const filteredRuns = runs.filter((run) => matchesHistoryFilter(run, filter));
  const dayGroups = groupHistoryRunsByDay(filteredRuns, nowMs);

  const toggleRunDiff = (runId: string) => {
    setExpandedRunIds((prev) => {
      const next = new Set(prev);
      if (next.has(runId)) next.delete(runId);
      else next.add(runId);
      return next;
    });
  };

  const toggleFileMeta = (key: string) => {
    setShowMetaKeys((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  return (
    <div data-memory-history-tab="" style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 14, flexWrap: "wrap" }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <h2 style={{ ...text(15, INK, 600), margin: 0, textWrap: "balance" }}>{webT("settings.memory.history.title")}</h2>
          <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{webT("settings.memory.history.subtitle")}</p>
        </div>

        <div role="group" aria-label={webT("settings.memory.history.filterAria")} style={{ display: "inline-flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          {FILTER_OPTIONS.map((option) => {
            const active = filter === option.id;
            return (
              <button
                key={option.id}
                type="button"
                aria-pressed={active}
                data-memory-history-filter={option.id}
                onClick={() => onFilterChange(option.id)}
                style={{
                  all: "unset", boxSizing: "border-box", cursor: "pointer", height: 28, paddingInline: 11, borderRadius: 8,
                  display: "inline-flex", alignItems: "center",
                  backgroundColor: active ? "var(--goat2-surface-muted, #F3F3F3)" : "var(--goat2-surface, #FFFFFF)",
                  border: active ? "1px solid var(--goat2-border-strong, #DFDFDF)" : "1px solid var(--goat2-border, #ECECEC)",
                  ...text(12, active ? INK : MUTED, active ? 600 : 500), whiteSpace: "nowrap",
                }}
              >
                {webT(option.labelKey)}
              </button>
            );
          })}
        </div>
      </div>

      {error ? (
        <div
          role="alert"
          data-memory-history-error=""
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            flexWrap: "wrap",
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-danger, #D83A3A)",
            borderRadius: 10,
            padding: "10px 14px",
            ...text(12, "var(--goat2-danger-text, var(--goat2-danger, #B42318))", 500),
          }}
        >
          <HostErrorText message={error} />
          {onRetry ? (
            <ActionButton onClick={onRetry}>{webT("settings.memory.retry")}</ActionButton>
          ) : null}
        </div>
      ) : null}

      {lastRevertResult ? (
        <div role="status" data-memory-revert-notice="" style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12, backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", border: "1px solid var(--goat2-border-strong, #DFDFDF)", borderRadius: 10, padding: "12px 14px" }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0, fontVariantNumeric: "tabular-nums" }}>
            <div style={text(13, INK, 600)}>
              {webT("settings.memory.history.revertedNotice", { count: lastRevertResult.restoredFiles.length })}
            </div>
            {lastRevertResult.skippedTombstoned > 0 ? (
              <div style={text(12, MUTED)}>
                {webT("settings.memory.history.skippedTombstones", { count: lastRevertResult.skippedTombstoned })}
              </div>
            ) : null}
            {lastRevertResult.mergedWithLaterEdits.length > 0 ? (
              <div style={text(12, MUTED)}>
                {webT("settings.memory.history.mergedLaterEdits", { paths: lastRevertResult.mergedWithLaterEdits.join(", ") })}
              </div>
            ) : null}
          </div>

          {onDismissRevertNotice ? (
            <button
              type="button"
              aria-label={webT("settings.memory.prompt.close")}
              data-memory-revert-notice-dismiss=""
              onClick={onDismissRevertNotice}
              style={{ all: "unset", boxSizing: "border-box", cursor: "pointer", display: "inline-flex", alignItems: "center", justifyContent: "center", width: 24, height: 24, borderRadius: 6, color: MUTED, flexShrink: 0 }}
            >
              <CloseGlyph />
            </button>
          ) : null}
        </div>
      ) : null}

      {unavailable ? (
        <section data-memory-history-unavailable="" style={{ ...CARD_STYLE, padding: "18px 20px", ...text(13, MUTED) }}>
          {webT("settings.memory.history.unavailable")}
        </section>
      ) : loading && runs.length === 0 ? (
        <LoadingSkeleton />
      ) : dayGroups.length === 0 ? (
        <section
          data-memory-history-empty=""
          style={{
            ...CARD_STYLE,
            padding: "20px 18px",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
            ...text(13, MUTED),
          }}
        >
          <span>{webT("settings.memory.history.empty")}</span>
          {runs.length > 0 && filter !== "all" ? (
            <ActionButton onClick={() => onFilterChange("all")}>
              {webT("settings.memory.history.showAll")}
            </ActionButton>
          ) : null}
        </section>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 18 }}>
          {dayGroups.map((group) => (
            <section key={group.dayKey} data-memory-history-day={group.dayKey} aria-label={group.label} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <h3 style={{ ...text(12, FAINT, 600), margin: 0, letterSpacing: "0.02em", fontVariantNumeric: "tabular-nums" }}>
                {group.label}
              </h3>

              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                {group.runs.map((run) => {
                  const isExpanded = expandedRunIds.has(run.runId);
                  const isReverting = revertingRunId === run.runId;
                  const isConfirming = confirmRevertRunId === run.runId;
                  const canRevert = run.revertible && run.revertedBy === undefined;
                  const fileCountLabel = run.files.length === 1
                    ? webT("settings.memory.history.filesOne")
                    : webT("settings.memory.history.filesOther", { count: run.files.length });
                  const actorDetail = run.actor.trim().length > 0 && run.actor !== run.deviceId
                    ? `${run.deviceId} (${run.actor})`
                    : run.deviceId;

                  return (
                    <article key={run.runId} data-memory-history-run={run.runId} style={{ ...CARD_STYLE, padding: "14px 16px", display: "flex", flexDirection: "column", gap: 12 }}>
                      <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
                        <div style={{ display: "flex", flexDirection: "column", gap: 5, minWidth: 0, flex: "1 1 260px" }}>
                          <div style={{ display: "flex", alignItems: "baseline", gap: 8, flexWrap: "wrap" }}>
                            <span style={{ ...text(14, INK, 500), fontVariantNumeric: "tabular-nums", maxWidth: "65ch" }}>
                              {formatRunFactsSummary(run)}
                            </span>
                            <span style={{ ...text(12, MUTED, 500), ...PILL_STYLE, fontVariantNumeric: "tabular-nums" }}>
                              {fileCountLabel}
                            </span>
                          </div>

                          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>
                            <span style={text(12, INK, 500)}>{webT(runKindLabelKey(run.kind))}</span>
                            <span aria-hidden="true" style={text(12, FAINT)}>·</span>
                            <span data-memory-run-time="">{formatRunClockTime(run.at, locale)}</span>
                            <span aria-hidden="true" style={text(12, FAINT)}>·</span>
                            <span style={{ overflowWrap: "anywhere" }}>{actorDetail}</span>
                            {run.revertedBy ? (
                              <span data-memory-run-reverted="" style={{ ...PILL_STYLE, border: "1px solid var(--goat2-border-strong, #DFDFDF)", ...text(12, MUTED, 600) }}>
                                {webT("settings.memory.history.revertedBadge")}
                              </span>
                            ) : null}
                          </div>
                        </div>

                        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", flexShrink: 0 }}>
                          <ActionButton expanded={isExpanded} onClick={() => toggleRunDiff(run.runId)} dataAttrs={{ "data-memory-run-diff-toggle": run.runId }}>
                            <ChevronGlyph open={isExpanded} />
                            <span>{isExpanded ? webT("settings.memory.history.hideDiff") : webT("settings.memory.history.viewDiff")}</span>
                          </ActionButton>

                          {canRevert && !isConfirming ? (
                            <ActionButton disabled={revertingRunId !== null} onClick={() => setConfirmRevertRunId(run.runId)} dataAttrs={{ "data-memory-run-revert": run.runId }}>
                              <RevertGlyph />
                              <span>{isReverting ? webT("settings.memory.history.reverting") : webT("settings.memory.history.revert")}</span>
                            </ActionButton>
                          ) : null}

                          {canRevert && isConfirming ? (
                            <>
                              <ActionButton
                                disabled={revertingRunId !== null}
                                onClick={() => { setConfirmRevertRunId(null); onRevertRun(run.runId); }}
                                dataAttrs={{ "data-memory-run-revert-confirm": run.runId }}
                              >
                                <RevertGlyph />
                                <span>{isReverting ? webT("settings.memory.history.reverting") : webT("settings.memory.history.confirmRevert")}</span>
                              </ActionButton>
                              <ActionButton disabled={revertingRunId !== null} onClick={() => setConfirmRevertRunId(null)} dataAttrs={{ "data-memory-run-revert-cancel": run.runId }}>
                                {webT("settings.memory.tree.cancel")}
                              </ActionButton>
                            </>
                          ) : null}
                        </div>
                      </div>

                      {isExpanded ? (
                        <div data-memory-run-diff-panel={run.runId} style={{ display: "flex", flexDirection: "column", gap: 10, borderTop: `1px solid ${LINE}`, paddingTop: 12 }}>
                          {run.files.length === 0 ? (
                            <div style={text(12, MUTED)}>{webT("settings.memory.file.noHistory")}</div>
                          ) : (
                            run.files.map((file) => {
                              const metaKey = `${run.runId}::${file.path}`;
                              return (
                                <FileDiffCard
                                  key={file.path}
                                  runId={run.runId}
                                  file={file}
                                  showMeta={showMetaKeys.has(metaKey)}
                                  onToggleMeta={() => toggleFileMeta(metaKey)}
                                />
                              );
                            })
                          )}
                        </div>
                      ) : null}
                    </article>
                  );
                })}
              </div>
            </section>
          ))}
        </div>
      )}
    </div>
  );
}
