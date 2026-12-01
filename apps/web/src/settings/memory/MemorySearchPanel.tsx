import type { FormEvent } from "react";
import type { MemoryIncompleteReason, MemoryScope, MemorySearchResult } from "../../host/memory.ts";
import { Button, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { formatRelativeMemoryTime } from "./memoryViewModel.ts";

export interface MemorySearchPanelProps {
  readonly query: string;
  readonly activeQuery: string;
  readonly scope: MemoryScope | "all";
  readonly loading: boolean;
  readonly error: string | null;
  readonly result: MemorySearchResult | null;
  readonly nowMs?: number | undefined;
  readonly onQueryChange: (next: string) => void;
  readonly onScopeChange: (next: MemoryScope | "all") => void;
  readonly onSubmit: (query: string, scope: MemoryScope | "all") => void;
  readonly onClear: () => void;
  readonly onSelectFile: (path: string) => void;
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
}

const SCOPE_OPTIONS: ReadonlyArray<{ readonly value: MemoryScope | "all"; readonly label: string }> = [
  { value: "all", label: "All" },
  { value: "user", label: "User" },
  { value: "project", label: "Projects" },
  { value: "thread", label: "Threads" },
];

function incompleteNoticeText(reasons: readonly MemoryIncompleteReason[]): string {
  if (reasons.includes("index_building")) {
    return "Search may be incomplete (index still building)";
  }
  if (reasons.includes("index_unavailable")) {
    return "Search may be incomplete (search index unavailable)";
  }
  if (reasons.includes("time_budget") || reasons.includes("byte_budget")) {
    return "Search may be incomplete (time or size limit reached)";
  }
  if (reasons.includes("result_cap")) {
    return "Showing top matches (result limit reached)";
  }
  return "Search may be incomplete";
}

function threadIdFromPath(path: string): string | null {
  if (!path.startsWith("threads/") || !path.endsWith(".md")) return null;
  const id = path.slice("threads/".length, -".md".length).trim();
  return id.length > 0 ? id : null;
}

export function MemorySearchPanel({
  query,
  activeQuery,
  scope,
  loading,
  error,
  result,
  nowMs,
  onQueryChange,
  onScopeChange,
  onSubmit,
  onClear,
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
    onSubmit(trimmed, scope);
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
        <select
          aria-label="Search scope"
          data-memory-search-scope=""
          value={scope}
          onChange={(event) => {
            const next = event.target.value as MemoryScope | "all";
            onScopeChange(next);
            if (trimmed.length > 0 && hasSearch) {
              onSubmit(trimmed, next);
            }
          }}
          style={{
            boxSizing: "border-box",
            height: 32,
            padding: "0 8px",
            borderRadius: 8,
            border: "1px solid var(--goat2-border-strong, #DADADA)",
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            ...text(12, INK, 500),
            cursor: "pointer",
          }}
        >
          {SCOPE_OPTIONS.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </select>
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
                const updatedLabel = formatRelativeMemoryTime(hit.updatedAt, nowMs);
                const lineLabel =
                  hit.endLine > hit.line ? `Lines ${hit.line}–${hit.endLine}` : `Line ${hit.line}`;
                const threadId = hit.kind === "thread" ? threadIdFromPath(hit.path) : null;
                return (
                  <div
                    key={`${hit.path}:${hit.line}:${index}`}
                    style={{
                      display: "flex",
                      alignItems: "stretch",
                      gap: 6,
                    }}
                  >
                    <button
                      type="button"
                      data-memory-search-hit={hit.path}
                      onClick={() => onSelectFile(hit.path)}
                      style={{
                        all: "unset",
                        boxSizing: "border-box",
                        flex: "1 1 0%",
                        minWidth: 0,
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
                          <span style={text(11, FAINT)}>{lineLabel}</span>
                          {hit.matchKind === "exact" ? (
                            <span
                              style={{
                                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                                border: "1px solid var(--goat2-border, #ECECEC)",
                                borderRadius: 999,
                                padding: "0 6px",
                                ...text(11, MUTED, 600),
                              }}
                            >
                              Exact
                            </span>
                          ) : null}
                        </div>
                        <span style={{ ...text(11, FAINT), whiteSpace: "nowrap" }}>
                          {updatedLabel}
                        </span>
                      </div>
                      <div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                        {hit.excerpt}
                      </div>
                    </button>
                    {threadId && onOpenThread ? (
                      <Button onClick={() => onOpenThread(threadId)}>
                        Open thread
                      </Button>
                    ) : null}
                  </div>
                );
              })}

              <div data-memory-search-meta="" style={text(11, FAINT)}>
                Searched {result.scannedFiles} {result.scannedFiles === 1 ? "file" : "files"}
              </div>
            </div>
          )}
        </div>
      ) : null}
    </section>
  );
}
