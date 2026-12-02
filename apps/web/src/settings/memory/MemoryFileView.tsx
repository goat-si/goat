import { useState, type CSSProperties } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import type { MemoryFileDocument } from "../../host/memory.ts";
import { Button, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import {
  extractMarkdownHistoryLines,
  formatMemoryBytes,
  formatRelativeMemoryTime,
  summarizeHistoryEntry,
} from "./memoryViewModel.ts";

export interface MemoryFileViewProps {
  readonly file: MemoryFileDocument | null;
  readonly loading: boolean;
  readonly loadingHistory: boolean;
  readonly error: string | null;
  readonly showHistory: boolean;
  readonly nowMs?: number | undefined;
  readonly onToggleHistory: () => void;
  readonly onEdit: () => void;
  readonly onForgetFile: () => void;
  readonly onForgetHistoryLine: (sentence: string) => void;
  readonly onSelectFile?: ((path: string) => void) | undefined;
}

const REMARK_PLUGINS = [remarkGfm];

const MARKDOWN_COMPONENTS: Components = {
  h1: ({ children }) => (
    <h1 style={{ ...text(18, INK, 600), lineHeight: 1.3, textWrap: "balance", margin: "0 0 12px" }}>{children}</h1>
  ),
  h2: ({ children }) => (
    <h2
      style={{
        ...text(15, INK, 600),
        lineHeight: 1.35,
        textWrap: "balance",
        margin: "18px 0 10px",
        paddingBottom: 6,
        borderBottom: `1px solid ${LINE}`,
      }}
    >
      {children}
    </h2>
  ),
  h3: ({ children }) => (
    <h3 style={{ ...text(14, INK, 600), lineHeight: 1.4, textWrap: "balance", margin: "14px 0 6px" }}>{children}</h3>
  ),
  p: ({ children }) => (
    <p style={{ ...text(13, INK), lineHeight: 1.55, maxWidth: "65ch", margin: "0 0 10px", overflowWrap: "anywhere" }}>{children}</p>
  ),
  ul: ({ children }) => (
    <ul style={{ margin: "0 0 12px", paddingLeft: 18, display: "flex", flexDirection: "column", gap: 6 }}>
      {children}
    </ul>
  ),
  ol: ({ children }) => (
    <ol style={{ margin: "0 0 12px", paddingLeft: 18, display: "flex", flexDirection: "column", gap: 6 }}>
      {children}
    </ol>
  ),
  li: ({ children }) => (
    <li style={{ ...text(13, INK), lineHeight: 1.55, maxWidth: "65ch", overflowWrap: "anywhere" }}>{children}</li>
  ),
  blockquote: ({ children }) => (
    <blockquote
      style={{
        margin: "0 0 12px",
        padding: "10px 12px",
        borderRadius: 8,
        backgroundColor: "var(--goat2-surface-subtle)",
        border: "1px solid var(--goat2-border)",
        color: MUTED,
        lineHeight: 1.55,
        maxWidth: "65ch",
      }}
    >
      {children}
    </blockquote>
  ),
  code: ({ children, className }) => {
    const isBlock = typeof className === "string" && className.includes("language-");
    return (
      <code
        style={{
          fontFamily: "var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace)",
          fontSize: 12,
          ...(isBlock
            ? { display: "block", whiteSpace: "pre-wrap", overflowWrap: "anywhere" }
            : {
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                padding: "1px 5px",
                borderRadius: 4,
              }),
        }}
      >
        {children}
      </code>
    );
  },
  pre: ({ children }) => (
    <pre
      style={{
        margin: "0 0 10px",
        padding: "10px 12px",
        borderRadius: 8,
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        overflowX: "auto",
      }}
    >
      {children}
    </pre>
  ),
  a: ({ children, href }) => (
    <a
      href={href}
      target="_blank"
      rel="noopener noreferrer"
      style={{ color: "var(--goat2-accent-blue, #0169CC)", textDecoration: "underline" }}
    >
      {children}
    </a>
  ),
  img: ({ alt, src }) => {
    const label = alt?.trim() ? `Image: ${alt.trim()}` : "External image";
    const safeHref = typeof src === "string" && /^https?:\/\//i.test(src) ? src : null;
    if (safeHref) {
      return (
        <a
          href={safeHref}
          target="_blank"
          rel="noopener noreferrer"
          data-memory-blocked-image=""
          style={{ color: MUTED, textDecoration: "underline" }}
        >
          [{label}]
        </a>
      );
    }
    return (
      <span data-memory-blocked-image="" style={{ color: MUTED }}>
        [{label}]
      </span>
    );
  },
  table: ({ children }) => (
    <div style={{ overflowX: "auto", margin: "0 0 10px" }}>
      <table style={{ width: "100%", borderCollapse: "collapse", ...text(12, INK) }}>
        {children}
      </table>
    </div>
  ),
  th: ({ children }) => (
    <th
      style={{
        textAlign: "left",
        padding: "6px 8px",
        borderBottom: `1px solid var(--goat2-border-strong, #DADADA)`,
        fontWeight: 600,
      }}
    >
      {children}
    </th>
  ),
  td: ({ children }) => (
    <td style={{ padding: "6px 8px", borderBottom: `1px solid ${LINE}` }}>{children}</td>
  ),
};

const ACTION_CHIP_STYLE: CSSProperties = {
  all: "unset",
  boxSizing: "border-box",
  display: "inline-flex",
  alignItems: "center",
  height: 28,
  paddingInline: 10,
  borderRadius: 8,
  cursor: "pointer",
  boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
  flexShrink: 0,
};

export function MemoryFileView({
  file,
  loading,
  loadingHistory,
  error,
  showHistory,
  nowMs,
  onToggleHistory,
  onEdit,
  onForgetFile,
  onForgetHistoryLine,
  onSelectFile,
}: MemoryFileViewProps) {
  const [activeHistoryId, setActiveHistoryId] = useState<string | null>(null);

  if (loading && !file) {
    return (
      <div data-memory-file-view-loading="" style={{ padding: "24px 12px", ...text(13, MUTED) }}>
        Loading memory file…
      </div>
    );
  }

  if (!file) {
    return (
      <div
        data-memory-file-view-empty=""
        style={{
          padding: "24px 12px",
          display: "flex",
          flexDirection: "column",
          gap: 8,
        }}
      >
        {error ? (
          <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
            {error}
          </div>
        ) : (
          <span style={text(13, MUTED)}>Select a memory file to read or edit it.</span>
        )}
      </div>
    );
  }

  const markdownHistoryLines = extractMarkdownHistoryLines(file.content);
  const savedHistoryEntries = file.history ?? [];
  const updatedLabel = formatRelativeMemoryTime(file.updatedAt, nowMs);

  return (
    <article
      aria-label={file.path}
      data-memory-file-view=""
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 14,
        minWidth: 0,
      }}
    >
      <header
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
          paddingBottom: 12,
          borderBottom: `1px solid ${LINE}`,
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <code
            style={{
              ...text(14, INK, 600),
              fontFamily: "var(--font-mono, ui-monospace, monospace)",
              overflowWrap: "anywhere",
            }}
          >
            {file.path}
          </code>
          <span style={text(12, FAINT)}>
            Updated {updatedLabel} · {formatMemoryBytes(file.bytes)} ·{" "}
            {file.synced ? "Synced" : "Local only"}
          </span>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", flexShrink: 0 }}>
          <button
            type="button"
            aria-expanded={showHistory}
            data-memory-history-toggle=""
            onClick={onToggleHistory}
            style={{
              ...ACTION_CHIP_STYLE,
              backgroundColor: showHistory
                ? "var(--goat2-surface-muted, #F3F3F3)"
                : "transparent",
            }}
          >
            <span style={{ ...text(12, INK, 500), lineHeight: "16px", whiteSpace: "nowrap" }}>
              History
            </span>
          </button>
          <Button onClick={onEdit}>Edit</Button>
          <button
            type="button"
            data-memory-forget-file=""
            onClick={onForgetFile}
            style={{
              ...ACTION_CHIP_STYLE,
              boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
            }}
          >
            <span
              style={{
                ...text(12, "var(--goat2-danger, #D83A3A)", 500),
                lineHeight: "16px",
                whiteSpace: "nowrap",
              }}
            >
              Forget this file…
            </span>
          </button>
        </div>
      </header>

      {error ? (
        <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
          {error}
        </div>
      ) : null}

      {file.conflicts.length > 0 ? (() => {
        const firstConflict = file.conflicts[0];
        return (
          <div
            role="status"
            data-memory-file-conflicts=""
            style={{
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              border: "1px solid var(--goat2-status-warn, #C27A0E)",
              borderRadius: 8,
              padding: "8px 10px",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              flexWrap: "wrap",
            }}
          >
            <span style={text(12, "var(--goat2-status-warn, #C27A0E)", 500)}>
              {file.conflicts.length === 1
                ? "1 conflicting copy exists from another device."
                : `${file.conflicts.length} conflicting copies exist from other devices.`}
            </span>
            {onSelectFile && firstConflict ? (
              <Button onClick={() => onSelectFile(firstConflict)}>
                Open conflict copy
              </Button>
            ) : null}
          </div>
        );
      })() : null}

      <div data-memory-markdown-body="" style={{ minWidth: 0 }}>
        <Markdown remarkPlugins={REMARK_PLUGINS} components={MARKDOWN_COMPONENTS}>
          {file.content}
        </Markdown>
      </div>

      {markdownHistoryLines.length > 0 ? (
        <section
          aria-label="History entries"
          data-memory-history-lines=""
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 8,
            paddingTop: 12,
            borderTop: `1px solid ${LINE}`,
          }}
        >
          <div style={{ ...text(12, FAINT, 600), letterSpacing: "0.02em", textTransform: "uppercase" }}>
            History entries
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            {markdownHistoryLines.map((line) => {
              const rowKey = `md:${line.id}`;
              const highlighted = activeHistoryId === rowKey;
              return (
                <div
                  key={line.id}
                  data-memory-history-line={line.id}
                  onMouseEnter={() => setActiveHistoryId(rowKey)}
                  onMouseLeave={() => setActiveHistoryId((current) => (current === rowKey ? null : current))}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 10,
                    padding: "7px 10px",
                    borderRadius: 8,
                    border: "1px solid var(--goat2-border, #ECECEC)",
                    backgroundColor: highlighted
                      ? "var(--goat2-surface-muted, #F3F3F3)"
                      : "var(--goat2-surface-subtle, #FAFAFA)",
                  }}
                >
                  <span style={{ ...text(12, INK), overflowWrap: "anywhere", minWidth: 0 }}>
                    {line.text}
                  </span>
                  <button
                    type="button"
                    aria-label="Forget history line"
                    data-memory-forget-history-line=""
                    onFocus={() => setActiveHistoryId(rowKey)}
                    onBlur={() => setActiveHistoryId((current) => (current === rowKey ? null : current))}
                    onClick={() => onForgetHistoryLine(line.text)}
                    style={{
                      all: "unset",
                      boxSizing: "border-box",
                      display: "inline-flex",
                      alignItems: "center",
                      height: 24,
                      paddingInline: 8,
                      borderRadius: 6,
                      cursor: "pointer",
                      flexShrink: 0,
                      opacity: highlighted ? 1 : 0.72,
                      boxShadow: highlighted
                        ? "var(--goat2-danger, #D83A3A) 0px 0px 0px 1px inset"
                        : "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
                    }}
                  >
                    <span
                      style={{
                        ...text(11, highlighted ? "var(--goat2-danger, #D83A3A)" : MUTED, 500),
                        whiteSpace: "nowrap",
                      }}
                    >
                      Forget…
                    </span>
                  </button>
                </div>
              );
            })}
          </div>
        </section>
      ) : null}

      {showHistory ? (
        <section
          aria-label="File change history"
          data-memory-history-panel=""
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 8,
            paddingTop: 12,
            borderTop: `1px solid ${LINE}`,
          }}
        >
          <div style={{ ...text(12, FAINT, 600), letterSpacing: "0.02em", textTransform: "uppercase" }}>
            Saved changes
          </div>
          {loadingHistory ? (
            <span style={text(12, MUTED)}>Loading history…</span>
          ) : savedHistoryEntries.length === 0 ? (
            <span style={text(12, MUTED)}>No saved change entries yet.</span>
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
                      borderRadius: 8,
                      border: "1px solid var(--goat2-border, #ECECEC)",
                      backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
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
                          ...text(11, INK, 600),
                          fontFamily: "var(--font-mono, ui-monospace, monospace)",
                        }}
                      >
                        {entry.revision}
                      </code>
                      <span style={text(11, FAINT)}>
                        {formatRelativeMemoryTime(entry.at, nowMs)} · {entry.actor}
                      </span>
                    </div>
                    <span style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                      {summaryLine}
                    </span>
                  </div>
                );
              })}
            </div>
          )}
        </section>
      ) : null}
    </article>
  );
}
