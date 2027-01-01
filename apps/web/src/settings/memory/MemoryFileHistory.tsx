// What a memory file remembers below its body: sentences that can be forgotten one by one, and saved changes.
import type { CSSProperties } from "react";
import type { MemoryFileDocument } from "../../host/memory.ts";
import { useWebT } from "../../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import {
  extractMarkdownCurrentLines,
  extractMarkdownHistoryLines,
  formatRelativeMemoryTime,
  summarizeHistoryEntry,
  type MarkdownHistoryLine,
} from "./memoryViewModel.ts";

const COUNT_STYLE: CSSProperties = {
  ...text(12, FAINT, 500),
  fontVariantNumeric: "tabular-nums",
};

function SectionLineList({
  title,
  lines,
  kind,
  onForgetLine,
}: {
  readonly title: string;
  readonly lines: readonly MarkdownHistoryLine[];
  readonly kind: "current" | "history";
  readonly onForgetLine: (sentence: string) => void;
}) {
  const webT = useWebT();
  return (
    <section
      aria-label={title}
      {...(kind === "current"
        ? { "data-memory-current-lines": "" }
        : { "data-memory-history-lines": "" })}
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 8,
        paddingTop: 12,
        borderTop: `1px solid ${LINE}`,
      }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <span style={text(12, FAINT, 600)}>
          {title}
        </span>
        <span style={COUNT_STYLE}>{lines.length}</span>
      </div>
      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        {lines.map((line) => (
          <div
            key={line.id}
            {...(kind === "history"
              ? { "data-memory-history-line": line.id }
              : { "data-memory-current-line": line.id })}
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              borderRadius: "var(--radius-control)",
              marginInline: -8,
              padding: "4px 8px",
            }}
          >
            <span style={{ ...text(12, INK), overflowWrap: "anywhere", minWidth: 0 }}>{line.text}</span>
            <button
              type="button"
              className="memory-danger-btn"
              aria-label={webT("settings.memory.file.forgetLineAria")}
              {...(kind === "history"
                ? { "data-memory-forget-history-line": "" }
                : { "data-memory-forget-current-line": "" })}
              onClick={() => onForgetLine(line.text)}
              style={{
                appearance: "none",
                border: "none",
                boxSizing: "border-box",
                display: "inline-flex",
                alignItems: "center",
                height: 24,
                margin: 0,
                paddingBlock: 0,
                paddingInline: 8,
                borderRadius: "var(--radius-mark)",
                cursor: "pointer",
                flexShrink: 0,
                boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
              }}
            >
              <span
                style={{
                  ...text(12, MUTED, 500),
                  whiteSpace: "nowrap",
                }}
              >
                {webT("settings.memory.file.forgetLine")}
              </span>
            </button>
          </div>
        ))}
      </div>
    </section>
  );
}

export function MemoryFileHistory({
  file,
  nowMs,
  showHistory,
  loadingHistory,
  onForgetLine,
}: {
  readonly file: MemoryFileDocument;
  readonly nowMs?: number | undefined;
  readonly showHistory: boolean;
  readonly loadingHistory: boolean;
  readonly onForgetLine: (sentence: string) => void;
}) {
  const webT = useWebT();
  const currentLines = extractMarkdownCurrentLines(file.content);
  const historyLines = extractMarkdownHistoryLines(file.content);
  const savedHistoryEntries = file.history ?? [];

  return (
    <>
      {currentLines.length > 0 ? (
        <SectionLineList
          title={webT("settings.memory.file.currentSection")}
          lines={currentLines}
          kind="current"
          onForgetLine={onForgetLine}
        />
      ) : null}

      {historyLines.length > 0 ? (
        <SectionLineList
          title={webT("settings.memory.file.historySection")}
          lines={historyLines}
          kind="history"
          onForgetLine={onForgetLine}
        />
      ) : null}

      {showHistory ? (
        <section
          aria-label={webT("settings.memory.file.savedChanges")}
          data-memory-history-panel=""
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 8,
            paddingTop: 12,
            borderTop: `1px solid ${LINE}`,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <span style={text(12, FAINT, 600)}>
              {webT("settings.memory.file.savedChanges")}
            </span>
            {savedHistoryEntries.length > 0 ? (
              <span style={COUNT_STYLE}>
                {savedHistoryEntries.length}
              </span>
            ) : null}
          </div>
          {loadingHistory ? (
            <span style={text(12, MUTED)}>{webT("settings.memory.file.loadingHistory")}</span>
          ) : savedHistoryEntries.length === 0 ? (
            <span style={text(12, MUTED)}>{webT("settings.memory.file.noHistory")}</span>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {savedHistoryEntries.map((entry) => {
                const summaryLine = summarizeHistoryEntry(entry);
                return (
                  <div
                    key={entry.revision}
                    data-memory-history-entry={entry.revision}
                    style={{
                      display: "flex",
                      flexDirection: "column",
                      gap: 3,
                      padding: "7px 10px",
                      borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                      backgroundColor: "var(--surface-code-well)",
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                        flexWrap: "wrap",
                      }}
                    >
                      <code
                        style={{
                          ...text(12, INK, 600),
                          fontFamily: "var(--font-mono, ui-monospace, monospace)",
                        }}
                      >
                        {entry.revision}
                      </code>
                      <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>
                        {formatRelativeMemoryTime(entry.at, nowMs)} · {entry.actor}
                      </span>
                    </div>
                    <span style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>{summaryLine}</span>
                  </div>
                );
              })}
            </div>
          )}
        </section>
      ) : null}
    </>
  );
}
