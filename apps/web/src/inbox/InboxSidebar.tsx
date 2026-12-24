// Unified Inbox left sidebar: flat inline search, Waiting (N) header with compact category filter,
// and strict 2-line selectable rows (blue needs-you dot, title, relative age, kind tag, 1-line summary).
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import { useRef } from "react";
import { useAtomValue } from "@effect/atom-react";
import { orderDecisionQueue, type DecisionItem } from "../lib/decisionInboxAtoms";
import { SearchIcon, XIcon } from "../components/solar";
import { useOptionalHostNow } from "../host/HostProvider.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useWebT } from "../i18n/index.ts";
import { decisionInbox } from "../state/decisionInbox";
import { useThreadShell } from "../state/entities";
import { inboxCardRows, type InboxCardRow } from "./feed";
import {
  buildInboxEntries,
  decisionAge,
  itemKindLabel,
  itemSummary,
  resolveInboxItemMeta,
  type InboxFilter,
} from "./inboxModel";
import { inboxSourceAtom } from "./source";
import "./inbox.css";
import "../motion/microMotion.css";
import { EmptyList } from "../components/ui/empty";

export interface InboxSidebarProps {
  readonly selectedKey: string | null;
  readonly onSelectKey: (key: string) => void;
  readonly query: string;
  readonly onQueryChange: (query: string) => void;
  readonly filter: InboxFilter;
  readonly onFilterChange: (filter: InboxFilter) => void;
  readonly skipOrder?: ReadonlyArray<string>;
}

function SidebarLoadingSkeleton() {
  const t = useWebT();
  return (
    <div
      role="status"
      aria-busy="true"
      aria-label={t("inbox.loadingAria")}
      data-inbox-loading=""
      className="flex flex-col"
    >
      <span className="sr-only">{t("inbox.loadingSr")}</span>
      <div data-goat-skeleton-delay="" aria-hidden="true" className="flex flex-col gap-0.5">
        {[0, 1, 2].map((row) => (
          <div
            key={row}
            className="flex h-[57px] flex-col justify-center gap-2 px-2.5"
          >
            <div className="flex items-center justify-between gap-2">
              <span style={{ backgroundColor: "var(--segment-track)" }} className="goat2-skeleton-bar h-3.5 w-32" />
              <span style={{ backgroundColor: "var(--segment-track)" }} className="goat2-skeleton-bar h-3 w-10" />
            </div>
            <div className="flex items-center gap-1.5">
              <span style={{ backgroundColor: "var(--segment-track)" }} className="goat2-skeleton-bar h-3 w-14 shrink-0" />
              <span style={{ backgroundColor: "var(--segment-track)" }} className="goat2-skeleton-bar h-3 w-28 max-w-full" />
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}

function InboxSidebarItemRow({
  item,
  selected,
  nowMs,
  onSelect,
}: {
  readonly item: DecisionItem;
  readonly selected: boolean;
  readonly nowMs: number;
  readonly onSelect: () => void;
}) {
  const t = useWebT();
  const source = useAtomValue(inboxSourceAtom);
  const meta = resolveInboxItemMeta(item, source);
  const shell = useThreadShell(item.ref);
  const parentShell = useThreadShell(item.routing.parentRef ?? null);
  const parentTitle = parentShell?.title || item.routing.parentTitle;
  const title = shell?.title || item.routing.threadTitle || t("inbox.untitledThread");
  const label = itemKindLabel(item, t);
  const summary = goatBotPreviewText(itemSummary(item, t)) || label;
  const machineLabel = meta.machine ? t("inbox.onMachine", { machine: meta.machine.name || meta.machine.nodeId }) : null;
  const secondaryText = machineLabel
    ? `${machineLabel} · ${summary}`
    : parentTitle
      ? `${parentTitle} · ${summary}`
      : summary;

  return (
    <li className="list-none">
      <button
        type="button"
        data-inbox-item={item.id}
        data-selected={selected ? "true" : "false"}
        aria-current={selected ? "true" : undefined}
        aria-label={t("inbox.itemSelectAria", { title, kind: label, summary })}
        onClick={onSelect}
        className="goat2-inbox-row"
      >
        <span className="goat2-inbox-row-top">
          <span
            aria-hidden="true"
            className="goat2-inbox-dot"
            data-routed={item.routing.routedTo}
          />
          <span className="goat2-inbox-row-title">{title}</span>
          <time dateTime={item.createdAt} className="goat2-inbox-row-time">
            {decisionAge(item.createdAt, t, nowMs)}
          </time>
        </span>
        <span className="goat2-inbox-row-bottom">
          <span className="goat2-inbox-kind-pill">{label}</span>
          <span className="goat2-inbox-row-summary">{secondaryText}</span>
        </span>
      </button>
    </li>
  );
}

function InboxSidebarCardRow({
  row,
  selected,
  nowMs,
  onSelect,
}: {
  readonly row: InboxCardRow;
  readonly selected: boolean;
  readonly nowMs: number;
  readonly onSelect: () => void;
}) {
  const t = useWebT();
  const title = row.title || t("inbox.untitledThread");
  const label = t("inbox.kind.needsYou");
  const summary = goatBotPreviewText(row.summary) || t("inbox.needsYouFallback");

  if (row.outdated) {
    return (
      <li data-inbox-card={row.key} className="goat2-inbox-row-outdated">
        <p className="truncate text-xs font-medium text-foreground">{title}</p>
        <p className="mt-0.5 text-xs text-muted-foreground">
          {t("inbox.updateRemote", { machine: row.machineName ?? "" })}
        </p>
        <p className="mt-0.5 truncate text-xs text-foreground/80">{summary}</p>
      </li>
    );
  }

  const machineLabel = row.machineName ? t("inbox.onMachine", { machine: row.machineName }) : null;
  const secondaryText = machineLabel ? `${machineLabel} · ${summary}` : summary;

  return (
    <li className="list-none">
      <button
        type="button"
        data-inbox-card={row.key}
        data-selected={selected ? "true" : "false"}
        aria-current={selected ? "true" : undefined}
        aria-label={t("inbox.itemSelectAria", { title, kind: label, summary })}
        onClick={onSelect}
        className="goat2-inbox-row"
      >
        <span className="goat2-inbox-row-top">
          <span aria-hidden="true" className="goat2-inbox-dot" data-routed="person" />
          <span className="goat2-inbox-row-title">{title}</span>
          <time dateTime={row.at} className="goat2-inbox-row-time">
            {decisionAge(row.at, t, nowMs)}
          </time>
        </span>
        <span className="goat2-inbox-row-bottom">
          <span className="goat2-inbox-kind-pill">{label}</span>
          <span className="goat2-inbox-row-summary">{secondaryText}</span>
          {row.asks > 1 ? (
            <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
              {t("inbox.requestsOther", { count: row.asks })}
            </span>
          ) : null}
        </span>
      </button>
    </li>
  );
}

export function InboxSidebar({
  selectedKey,
  onSelectKey,
  query,
  onQueryChange,
  filter,
  onFilterChange,
  skipOrder = [],
}: InboxSidebarProps) {
  const t = useWebT();
  const now = useOptionalHostNow();
  const nowMs = now().getTime();
  const searchRef = useRef<HTMLInputElement>(null);
  const snapshot = useAtomValue(decisionInbox.itemsAtom);
  const source = useAtomValue(inboxSourceAtom);
  const loading = snapshot.isLoading || source.loading === true;
  const items = orderDecisionQueue(snapshot.items, skipOrder);
  const cardRows = inboxCardRows(source);
  const { entries, totalRequests } = buildInboxEntries(items, cardRows, source, filter, query, t);

  const effectiveSelectedKey =
    selectedKey && entries.some((entry) => entry.key === selectedKey)
      ? selectedKey
      : (entries.find((entry) => entry.kind === "item" || !entry.row.outdated)?.key ?? null);

  const filterPairs = [
    [
      { id: "all", label: t("inbox.filter.all") },
      { id: "decisions", label: t("inbox.filter.decisions") },
    ],
    [
      { id: "approvals", label: t("inbox.filter.approvals") },
      { id: "questions", label: t("inbox.filter.questions") },
    ],
  ] as const;

  const hasActiveFilter = filter !== "all" || query.trim().length > 0;
  const totalUnfiltered = items.length + cardRows.length;

  return (
    <aside
      data-inbox-sidebar=""
      aria-label={t("inbox.title")}
      className="goat2-inbox-sidebar"
    >
      <div className="goat2-inbox-search-row">
        <div className="goat2-inbox-search">
          <SearchIcon className="size-3.5 shrink-0" aria-hidden />
          <input
            ref={searchRef}
            type="search"
            value={query}
            onChange={(event) => onQueryChange(event.target.value)}
            onKeyDown={(event) => {
              if (isImeComposingEvent(event)) return;
              if (event.key === "Escape" && query.length > 0) {
                event.preventDefault();
                onQueryChange("");
              }
            }}
            placeholder={t("inbox.searchPlaceholder")}
            aria-label={t("inbox.searchAria")}
            data-inbox-search=""
            className="goat2-inbox-search-input"
          />
          {query.length > 0 ? (
            <button
              type="button"
              data-inbox-search-clear=""
              aria-label={t("inbox.searchClear")}
              onClick={() => {
                onQueryChange("");
                searchRef.current?.focus();
              }}
              className="goat2-inbox-search-clear"
            >
              <XIcon className="size-3" aria-hidden />
            </button>
          ) : null}
        </div>
      </div>

      <div className="goat2-inbox-section-bar">
        <div className="goat2-inbox-section-heading">
          <span data-inbox-waiting-count="">{t("inbox.waitingHeader", { count: totalRequests })}</span>
          {totalRequests > 0 ? (
            <span className="text-xs text-muted-foreground tabular-nums">
              {totalRequests === 1
                ? t("inbox.countOne", { count: totalRequests })
                : t("inbox.countOther", { count: totalRequests })}
            </span>
          ) : null}
        </div>
        <div
          role="group"
          aria-label={t("inbox.filter.aria")}
          data-inbox-filters=""
          className="goat2-inbox-filters goat2-segmented"
        >
          {/* Keep the last filter from wrapping onto a row by itself. */}
          {filterPairs.map((pair) => (
            <div key={pair[0].id} className="goat2-inbox-filter-pair">
              {pair.map((option) => (
                <button
                  key={option.id}
                  type="button"
                  data-inbox-filter={option.id}
                  aria-pressed={filter === option.id}
                  onClick={() => onFilterChange(option.id)}
                  className="goat2-inbox-filter-btn goat2-segment"
                >
                  {option.label}
                </button>
              ))}
            </div>
          ))}
        </div>
      </div>

      <div className="goat2-inbox-list-scroll">
        {loading && entries.length === 0 ? <SidebarLoadingSkeleton /> : null}
        {entries.length > 0 ? (
          <ul aria-label={t("inbox.listAria")} className="m-0 flex flex-col gap-0.5 p-0">
            {entries.map((entry) =>
              entry.kind === "item" ? (
                <InboxSidebarItemRow
                  key={entry.key}
                  item={entry.item}
                  selected={entry.key === effectiveSelectedKey}
                  nowMs={nowMs}
                  onSelect={() => onSelectKey(entry.key)}
                />
              ) : (
                <InboxSidebarCardRow
                  key={entry.key}
                  row={entry.row}
                  selected={entry.key === effectiveSelectedKey}
                  nowMs={nowMs}
                  onSelect={() => onSelectKey(entry.key)}
                />
              ),
            )}
          </ul>
        ) : !loading && hasActiveFilter && totalUnfiltered > 0 ? (
          <div className="flex flex-col items-start gap-2 px-2 py-4 text-xs">
            <p className="m-0 font-medium text-foreground">{t("inbox.filteredEmptyTitle")}</p>
            <button
              type="button"
              data-inbox-clear-filters=""
              onClick={() => {
                onQueryChange("");
                onFilterChange("all");
              }}
              className="cursor-pointer rounded-md border border-border bg-background px-2.5 py-1 text-xs font-medium text-foreground transition-colors hover:bg-accent"
            >
              {t("inbox.clearFilters")}
            </button>
          </div>
        ) : !loading ? (
          <EmptyList>{t("inbox.emptyDescription")}</EmptyList>
        ) : null}
      </div>
    </aside>
  );
}
