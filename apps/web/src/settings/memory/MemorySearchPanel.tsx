import { HostErrorText } from "../../i18n/HostErrorText";
import type { FormEvent } from "react";
import { V1Boundary } from "../../surfaces.ts";
import { V1SettingsSelect } from "../../surfaces.settings.ts";
import type { MemoryIncompleteReason, MemoryScope, MemorySearchResult } from "../../host/memory.ts";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../../i18n/index.ts";
import { Button, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { SearchIcon } from "./memoryIcons.tsx";
import { formatRelativeMemoryTime, type MemoryOverviewScopeFilter } from "./memoryViewModel.ts";
import "./memoryStyles.css";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";

export interface MemorySearchBotOption {
  readonly botId: string;
  readonly name: string;
}

export interface MemorySearchPanelProps {
  readonly query: string;
  readonly activeQuery: string;
  readonly scope: MemoryScope | "all";
  readonly overviewScope?: MemoryOverviewScopeFilter | undefined;
  readonly onOverviewScopeChange?: ((next: MemoryOverviewScopeFilter) => void) | undefined;
  readonly bots?: readonly MemorySearchBotOption[] | undefined;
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

const SCOPE_OPTIONS: ReadonlyArray<{
  readonly value: MemoryScope | "all";
  readonly labelKey: WebTranslationKey;
}> = [
  { value: "all", labelKey: "settings.memory.search.scopeAll" },
  { value: "user", labelKey: "settings.memory.search.scopeUser" },
  { value: "project", labelKey: "settings.memory.search.scopeProjects" },
  { value: "thread", labelKey: "settings.memory.search.scopeThreads" },
];

function incompleteNoticeText(
  reasons: readonly MemoryIncompleteReason[],
  webT: (key: WebTranslationKey, vars?: WebTranslationVars) => string,
): string {
  if (reasons.includes("index_building")) {
    return webT("settings.memory.search.incompleteBuilding");
  }
  if (reasons.includes("index_unavailable")) {
    return webT("settings.memory.search.incompleteUnavailable");
  }
  if (reasons.includes("time_budget") || reasons.includes("byte_budget")) {
    return webT("settings.memory.search.incompleteBudget");
  }
  if (reasons.includes("result_cap")) {
    return webT("settings.memory.search.incompleteCap");
  }
  return webT("settings.memory.search.incompleteGeneric");
}

function matchBadgeLabel(
  matchKind: string,
  webT: (key: WebTranslationKey, vars?: WebTranslationVars) => string,
): string | null {
  if (matchKind === "exact") return webT("settings.memory.search.matchExact");
  if (matchKind === "semantic") return webT("settings.memory.search.matchSemantic");
  if (matchKind === "hybrid") return webT("settings.memory.search.matchHybrid");
  return null;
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
  overviewScope,
  onOverviewScopeChange,
  bots,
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
  const imeForm = useImeSafeFormProps();
  const webT = useWebT();
  const trimmed = query.trim();
  const hasSearch = activeQuery.trim().length > 0;
  const showOverviewScope = onOverviewScopeChange !== undefined || overviewScope !== undefined;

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
      aria-label={webT("settings.memory.search.aria")}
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
      <form {...imeForm}
        onSubmit={handleSubmit}
        style={{
          display: "flex",
          alignItems: "center",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        <div
          style={{
            position: "relative",
            flex: "1 1 220px",
            minWidth: 0,
            display: "flex",
            alignItems: "center",
          }}
        >
          <span
            style={{
              position: "absolute",
              left: 10,
              display: "inline-flex",
              alignItems: "center",
              color: FAINT,
              pointerEvents: "none",
            }}
          >
            <SearchIcon size={14} />
          </span>
          <input
            type="search"
            aria-label={webT("settings.memory.search.aria")}
            placeholder={webT("settings.memory.search.placeholder")}
            value={query}
            onChange={(event) => onQueryChange(event.target.value)}
            style={{
              boxSizing: "border-box",
              width: "100%",
              minWidth: 0,
              height: 32,
              padding: "0 10px 0 32px",
              borderRadius: 8,
              border: "1px solid var(--goat2-border-strong, #DADADA)",
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              ...text(13, INK),
            }}
          />
        </div>

        {showOverviewScope ? (
          <V1Boundary data-memory-overview-scope="" style={{ display: "inline-flex", flexShrink: 0 }}>
            <V1SettingsSelect
              ariaLabel={webT("settings.memory.search.overviewScopeAria")}
              value={overviewScope ?? "all"}
              className="h-8 min-w-0 w-auto px-2.5 text-xs font-medium"
              options={[
                { value: "all", label: webT("settings.memory.search.scopeAll") },
                { value: "shared", label: webT("settings.memory.search.scopeShared") },
                ...(bots ?? []).map((bot) => ({
                  value: `bot:${bot.botId}`,
                  label: webT("settings.memory.search.scopeBot", { name: bot.name }),
                })),
              ]}
              onValueChange={(raw) => {
                const next: MemoryOverviewScopeFilter =
                  raw === "all" || raw === "shared"
                    ? raw
                    : raw.startsWith("bot:")
                      ? (raw as `bot:${string}`)
                      : "all";
                onOverviewScopeChange?.(next);
              }}
            />
          </V1Boundary>
        ) : null}

        <V1Boundary data-memory-search-scope="" style={{ display: "inline-flex", flexShrink: 0 }}>
          <V1SettingsSelect
            ariaLabel={webT("settings.memory.search.scopeAria")}
            value={scope}
            className="h-8 min-w-0 w-auto px-2.5 text-xs font-medium"
            options={SCOPE_OPTIONS.map((option) => ({
              value: option.value,
              label: webT(option.labelKey),
            }))}
            onValueChange={(raw) => {
              const next = raw as MemoryScope | "all";
              onScopeChange(next);
              if (trimmed.length > 0 && hasSearch) {
                onSubmit(trimmed, next);
              }
            }}
          />
        </V1Boundary>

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
          <span
            style={{
              ...text(13, "var(--goat2-primary-ink, #FFFFFF)", 500),
              lineHeight: "16px",
              whiteSpace: "nowrap",
            }}
          >
            {loading ? webT("settings.memory.search.searching") : webT("settings.memory.search.submit")}
          </span>
        </button>

        {query.length > 0 || hasSearch ? (
          <Button disabled={loading} onClick={onClear}>
            {webT("settings.memory.search.clear")}
          </Button>
        ) : null}
      </form>

      {error ? (
        <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
          <HostErrorText message={error} />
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
              {incompleteNoticeText(result.incompleteReasons, webT)}
            </div>
          ) : null}

          {result.hits.length === 0 ? (
            <p data-memory-search-empty="" style={{ ...text(13, MUTED), margin: 0 }}>
              {webT("settings.memory.search.empty")}
            </p>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {result.hits.map((hit, index) => {
                const updatedLabel = formatRelativeMemoryTime(hit.updatedAt, nowMs);
                const lineLabel =
                  hit.endLine > hit.line
                    ? webT("settings.memory.search.lineRange", { start: hit.line, end: hit.endLine })
                    : webT("settings.memory.search.lineSingle", { line: hit.line });
                const matchKind: string = hit.matchKind;
                const badgeText = matchBadgeLabel(matchKind, webT);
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
                      className="memory-chip-btn"
                      data-memory-search-hit={hit.path}
                      disabled={hit.kind === "external"}
                      onClick={hit.kind === "external" ? undefined : () => onSelectFile(hit.path)}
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
                        cursor: hit.kind === "external" ? "default" : "pointer",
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
                          <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>
                            {lineLabel}
                          </span>
                          {hit.kind === "external" && hit.externalSource ? (
                            <span data-memory-external-source="" style={text(12, MUTED, 600)}>
                              {hit.externalSource.label} · {webT("fleet.remoteMcp.scopeRead")}
                            </span>
                          ) : null}
                          {badgeText ? (
                            <span
                              data-memory-match-kind={matchKind}
                              style={{
                                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                                border: "1px solid var(--goat2-border, #ECECEC)",
                                borderRadius: 999,
                                padding: "0 6px",
                                ...text(12, MUTED, 600),
                              }}
                            >
                              {badgeText}
                            </span>
                          ) : null}
                        </div>
                        <span
                          style={{
                            ...text(12, FAINT),
                            whiteSpace: "nowrap",
                            fontVariantNumeric: "tabular-nums",
                          }}
                        >
                          {updatedLabel}
                        </span>
                      </div>
                      <div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                        {hit.excerpt}
                      </div>
                    </button>
                    {threadId && onOpenThread ? (
                      <Button onClick={() => onOpenThread(threadId)}>
                        {webT("settings.memory.search.openThread")}
                      </Button>
                    ) : null}
                  </div>
                );
              })}

              <div
                data-memory-search-meta=""
                style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}
              >
                {result.scannedFiles === 1
                  ? webT("settings.memory.search.searchedOne")
                  : webT("settings.memory.search.searchedOther", { count: result.scannedFiles })}
              </div>
            </div>
          )}
        </div>
      ) : null}
    </section>
  );
}
