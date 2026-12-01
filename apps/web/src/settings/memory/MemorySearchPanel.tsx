import type { FormEvent } from "react";
import type { MemorySearchResult } from "../../host/memory.ts";
import { Button, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { formatRelativeMemoryTime } from "./memoryViewModel.ts";

export interface MemorySearchPanelProps {
  readonly query: string;
  readonly activeQuery: string;
  readonly loading: boolean;
  readonly loadingMore: boolean;
  readonly error: string | null;
  readonly result: MemorySearchResult | null;
  readonly nowMs?: number | undefined;
  readonly onQueryChange: (next: string) => void;
  readonly onSubmit: (query: string) => void;
  readonly onClear: () => void;
  readonly onLoadMore: () => void;
  readonly onSelectFile: (path: string) => void;
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
}

function incompleteNoticeText(reasons: readonly string[]): string {
  if (reasons.length === 0) {
    return "Search may be incomplete (index still building)";
  }
  const hasIndexReason = reasons.some((reason) => {
    const lower = reason.toLowerCase();
    return lower.includes("index") || lower.includes("build") || lower.includes("missing");
  });
  if (hasIndexReason) {
    return "Search may be incomplete (index still building)";
  }
  return "Search may be incomplete (time or size limit reached)";
}

export function MemorySearchPanel({
  query,
  activeQuery,
  loading,
  loadingMore,
  error,
  result,
  nowMs,
  onQueryChange,
  onSubmit,
  onClear,
  onLoadMore,
  onSelectFile,
  onOpenThread,
}: MemorySearchPanelProps) {
  const trimmed = query.trim();
  const hasSearch = activeQuery.trim().length > 0;

  const handleSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (trimmed.length === 0) {
      onClear();
      return;
    }
    onSubmit(trimmed);
  };

  return (
    <section
      aria-label="Search memory"
      data-memory-search-panel=""
      style={{
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 12,
        padding: "12px 14px",
        display: "flex",
        flexDirection: "column",
        gap: 10,
      }}
    >
      <form
        onSubmit={handleSubmit}
        style={{
          display: "flex",
          alignItems: "center",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        <input
          type="search"
          aria-label="Search memory"
          placeholder="Search memory…"
          value={query}
          onChange={(event) => onQueryChange(event.target.value)}
          style={{
            boxSizing: "border-box",
            flex: "1 1 220px",
            minWidth: 0,
            height: 32,
            padding: "0 10px",
            borderRadius: 8,
            border: "1px solid var(--goat2-border-strong, #DADADA)",
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            ...text(13, INK),
            outline: "none",
          }}
        />
        <button
          type="submit"
          disabled={loading || trimmed.length === 0}
          style={{
            all: "unset",
            boxSizing: "border-box",
            display: "flex",
            alignItems: "center",
            height: 32,
            paddingInline: 12,
            borderRadius: 8,
            backgroundColor: INK,
            cursor: loading || trimmed.length === 0 ? "default" : "pointer",
            opacity: loading || trimmed.length === 0 ? 0.5 : 1,
            flexShrink: 0,
          }}
        >
          <span style={{ ...text(13, "var(--goat2-primary-ink, #FFFFFF)", 500), lineHeight: "16px", whiteSpace: "nowrap" }}>
            {loading ? "Searching…" : "Search"}
          </span>
        </button>
        {query.length > 0 || hasSearch ? (
          <Button disabled={loading} onClick={onClear}>
            Clear
          </Button>
        ) : null}
      </form>

      {error ? (
        <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
          {error}
        </div>
      ) : null}

      {hasSearch && result ? (
        <div
          data-memory-search-results=""
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 10,
            paddingTop: 8,
            borderTop: `1px solid ${LINE}`,
          }}
        >
          {result.incomplete ? (
            <div
              role="status"
              data-memory-search-incomplete=""
              style={{
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                border: "1px solid var(--goat2-status-warn, #C27A0E)",
                borderRadius: 8,
                padding: "8px 10px",
                ...text(12, "var(--goat2-status-warn, #C27A0E)", 500),
              }}
            >
              {incompleteNoticeText(result.incompleteReasons)}
            </div>
          ) : null}

          {result.hits.length === 0 ? (
            <p data-memory-search-empty="" style={{ ...text(13, MUTED), margin: 0 }}>
              No matches found. That does not prove it was never saved.
            </p>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {result.hits.map((hit, index) => {
                const updatedLabel = hit.updatedAt
                  ? formatRelativeMemoryTime(hit.updatedAt, nowMs)
                  : null;
                return (
                  <button
                    key={`${hit.path}:${hit.line ?? index}:${index}`}
                    type="button"
                    data-memory-search-hit={hit.path}
                    onClick={() => onSelectFile(hit.path)}
                    style={{
                      all: "unset",
                      boxSizing: "border-box",
                      display: "flex",
                      flexDirection: "column",
                      gap: 4,
                      padding: "8px 10px",
                      borderRadius: 8,
                      border: "1px solid var(--goat2-border, #ECECEC)",
                      backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                      cursor: "pointer",
                      textAlign: "left",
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
                      <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0, flexWrap: "wrap" }}>
                        <code
                          style={{
                            ...text(12, INK, 600),
                            fontFamily: "var(--font-mono, ui-monospace, monospace)",
                            overflowWrap: "anywhere",
                          }}
                        >
                          {hit.path}
                        </code>
                        {hit.heading ? (
                          <span style={text(11, MUTED)}>{hit.heading}</span>
                        ) : null}
                        {typeof hit.line === "number" ? (
                          <span style={text(11, FAINT)}>Line {hit.line}</span>
                        ) : null}
                      </div>
                      {updatedLabel ? (
                        <span style={{ ...text(11, FAINT), whiteSpace: "nowrap" }}>
                          {updatedLabel}
                        </span>
                      ) : null}
                    </div>
                    <div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                      {hit.snippet}
                    </div>
                  </button>
                );
              })}

              {result.nextCursor ? (
                <div style={{ display: "flex", justifyContent: "flex-start", paddingTop: 2 }}>
                  <Button disabled={loadingMore} onClick={onLoadMore}>
                    {loadingMore ? "Loading…" : "Show more results"}
                  </Button>
                </div>
              ) : null}
            </div>
          )}

          {result.relatedThreads.length > 0 ? (
            <div
              data-memory-related-threads=""
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 6,
                paddingTop: 8,
                borderTop: `1px solid ${LINE}`,
              }}
            >
              <div style={{ ...text(11, FAINT, 600), letterSpacing: "0.02em", textTransform: "uppercase" }}>
                Related conversations
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                {result.relatedThreads.map((thread) => {
                  const updatedLabel = thread.updatedAt
                    ? formatRelativeMemoryTime(thread.updatedAt, nowMs)
                    : null;
                  return (
                    <button
                      key={thread.threadId}
                      type="button"
                      disabled={!onOpenThread}
                      onClick={() => onOpenThread?.(thread.threadId)}
                      style={{
                        all: "unset",
                        boxSizing: "border-box",
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 10,
                        padding: "6px 8px",
                        borderRadius: 6,
                        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                        cursor: onOpenThread ? "pointer" : "default",
                        textAlign: "left",
                      }}
                    >
                      <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                        <span style={{ ...text(12, INK, 500), overflowWrap: "anywhere" }}>
                          {thread.title}
                        </span>
                        {thread.snippet ? (
                          <span style={{ ...text(11, MUTED), overflowWrap: "anywhere" }}>
                            {thread.snippet}
                          </span>
                        ) : null}
                      </div>
                      {updatedLabel ? (
                        <span style={{ ...text(11, FAINT), whiteSpace: "nowrap", flexShrink: 0 }}>
                          {updatedLabel}
                        </span>
                      ) : null}
                    </button>
                  );
                })}
              </div>
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
