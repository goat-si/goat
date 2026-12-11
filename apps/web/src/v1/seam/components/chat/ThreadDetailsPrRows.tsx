// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): v1 components/chat/ThreadDetailsPrRows.tsx @916b5ccc1b2.
import { useEffect, useState, type MouseEvent } from "react";
import type { ScopedThreadRef, ThreadPullRequestLink } from "@goat2/contracts";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useWebT, webT } from "../../../../i18n/index.ts";
import {
  ChevronDownIcon,
  ChevronUpIcon,
  GitPullRequestArrowIcon,
  GitPullRequestClosedIcon,
  GitPullRequestDraftIcon,
} from "../../../components/solar";
import { ThreadDetailsControl } from "../../../components/chat/ThreadDetailsControl";
import { THREAD_DETAILS_PANEL_ICON_CLASS } from "../../../components/chat/threadDetailsPanelStyles";
import { cn } from "../../../lib/utils";
import {
  resolveThreadCurrentBranch,
  resolveThreadPullRequests,
  useForgePort,
} from "../../goat2/forge/forgePort.ts";
import { pullRequestCardClickProps } from "../../goat2/forge/pullRequestExternalClick.ts";

type NormalizedPrState = "open" | "draft" | "merged" | "closed";

export interface ThreadDetailsPrRowItem {
  readonly key: string;
  readonly number: number;
  readonly title: string;
  readonly url: string;
  readonly state: NormalizedPrState;
  readonly summary?: PullRequestSummary;
}

export interface ThreadDetailsPrRowsProps {
  readonly threadRef?: ScopedThreadRef;
  readonly links?: ReadonlyArray<ThreadPullRequestLink>;
  readonly currentLink?: ThreadPullRequestLink | null;
  readonly pullRequests?: ReadonlyArray<PullRequestSummary>;
  readonly currentBranch?: string | null;
  readonly cwd?: string | null;
  readonly number?: number;
  readonly label?: string;
  readonly openAriaLabel?: string;
  readonly pr?: {
    readonly number?: number | undefined;
    readonly title?: string | undefined;
    readonly url?: string | undefined;
    readonly state?: string | undefined;
    readonly isDraft?: boolean | undefined;
  } | null | undefined;
  readonly status?: { readonly label?: string | undefined; readonly tone?: string | undefined } | null | undefined;
  readonly project?: { readonly workspaceRoot?: string | null | undefined } | null | undefined;
  readonly onOpen?: (event: MouseEvent<HTMLElement>) => void;
  readonly onOpenLink?: (event: MouseEvent<HTMLElement>, url: string) => void;
  readonly onOpenPullRequest?: (summary: PullRequestSummary) => void;
  readonly [key: string]: unknown;
}

function normalizeState(state?: string | null, isDraft?: boolean): NormalizedPrState {
  if (isDraft) return "draft";
  const lowered = (state ?? "").toLowerCase();
  if (lowered === "merged") return "merged";
  if (lowered === "closed") return "closed";
  if (lowered === "draft") return "draft";
  return "open";
}

function stateBadgeLabel(state: NormalizedPrState): string {
  switch (state) {
    case "draft":
      return webT("threadPr.state.draft");
    case "merged":
      return webT("threadPr.state.merged");
    case "closed":
      return webT("threadPr.state.closed");
    default:
      return webT("threadPr.state.open");
  }
}

function stateIconClass(state: NormalizedPrState): string {
  switch (state) {
    case "open":
      return "text-success";
    case "merged":
      return "text-info";
    case "closed":
      return "text-destructive";
    case "draft":
      return "text-muted-foreground";
  }
}

function PrStateGlyph({ state }: { readonly state: NormalizedPrState }) {
  const iconClass = cn(THREAD_DETAILS_PANEL_ICON_CLASS, stateIconClass(state));
  if (state === "draft") return <GitPullRequestDraftIcon className={iconClass} aria-hidden />;
  if (state === "closed" || state === "merged") {
    return <GitPullRequestClosedIcon className={iconClass} aria-hidden />;
  }
  return <GitPullRequestArrowIcon className={iconClass} aria-hidden />;
}

function fromSummary(summary: PullRequestSummary): ThreadDetailsPrRowItem {
  return {
    key: `${summary.host}/${summary.repository}#${summary.number}`,
    number: summary.number,
    title: summary.title.trim(),
    url: summary.url,
    state: normalizeState(summary.state, summary.isDraft),
    summary,
  };
}

function fromLink(link: ThreadPullRequestLink): ThreadDetailsPrRowItem {
  const snapshot = link.snapshot ?? null;
  return {
    key: `${link.host ?? ""}/${link.repository}#${link.number}`,
    number: link.number,
    title: snapshot?.title?.trim() ?? "",
    url: link.url,
    state: normalizeState(snapshot?.state, false),
  };
}

function collectPropRows(props: ThreadDetailsPrRowsProps): ThreadDetailsPrRowItem[] {
  const seen = new Set<string>();
  const rows: ThreadDetailsPrRowItem[] = [];
  const push = (row: ThreadDetailsPrRowItem) => {
    const dedupeKey = row.url || `${row.number}`;
    if (seen.has(dedupeKey)) return;
    seen.add(dedupeKey);
    rows.push(row);
  };

  if (props.pullRequests) {
    for (const summary of props.pullRequests) push(fromSummary(summary));
  }

  if (props.currentLink) {
    push(fromLink(props.currentLink));
  } else if (props.number !== undefined) {
    const rawLabel = typeof props.label === "string" ? props.label : "";
    const strippedTitle = rawLabel.replace(new RegExp(`^#${props.number}\\s*:?\\s*`), "").trim();
    const prObj = props.pr;
    const title = prObj?.title?.trim() || strippedTitle;
    const url =
      prObj?.url ??
      (typeof props.openAriaLabel === "string" && props.openAriaLabel.startsWith("http")
        ? props.openAriaLabel
        : "");
    push({
      key: `primary#${props.number}`,
      number: props.number,
      title,
      url,
      state: normalizeState(prObj?.state ?? props.status?.label, prObj?.isDraft),
    });
  }

  if (props.links) {
    for (const link of props.links) {
      push(fromLink(link));
    }
  }

  return rows;
}

export function ThreadDetailsPrRows(props: ThreadDetailsPrRowsProps) {
  const t = useWebT();
  const [expanded, setExpanded] = useState(false);
  const [livePrs, setLivePrs] = useState<ReadonlyArray<PullRequestSummary>>([]);
  const client = useOptionalHostClient();
  const { port, enabled: forgeEnabled, version: forgeVersion } = useForgePort(client);

  const propRows = collectPropRows(props);
  const resolvedThreadId = props.threadRef?.threadId ?? null;
  const currentBranch = props.currentBranch ?? resolveThreadCurrentBranch(client, resolvedThreadId);
  const hasExplicitPullRequests = (props.pullRequests?.length ?? 0) > 0;
  const shouldFetchLive = !hasExplicitPullRequests && forgeEnabled && Boolean(resolvedThreadId);

  // ratchet-allow react-effect-hooks -- subscribes to host ForgePort thread PR status for all linked PRs when explicit summaries were not supplied
  useEffect(() => {
    if (!shouldFetchLive || !resolvedThreadId) {
      setLivePrs([]);
      return;
    }
    let cancelled = false;
    void port
      .getThreadPullRequest({ threadId: resolvedThreadId })
      .then((result) => {
        if (!cancelled) setLivePrs(resolveThreadPullRequests(result, currentBranch));
      })
      .catch(() => {
        if (!cancelled) setLivePrs([]);
      });
    return () => {
      cancelled = true;
    };
  }, [shouldFetchLive, resolvedThreadId, currentBranch, port, forgeVersion]);

  const rows = (() => {
    if (hasExplicitPullRequests || livePrs.length === 0) return propRows;
    const seenUrls = new Set<string>();
    const seenKeys = new Set<string>();
    const merged: ThreadDetailsPrRowItem[] = [];
    for (const summary of livePrs) {
      const item = fromSummary(summary);
      if (item.url) seenUrls.add(item.url);
      seenKeys.add(item.key);
      merged.push(item);
    }
    for (const row of propRows) {
      if ((row.url && seenUrls.has(row.url)) || seenKeys.has(row.key)) continue;
      if (row.url) seenUrls.add(row.url);
      seenKeys.add(row.key);
      merged.push(row);
    }
    return merged;
  })();
  if (rows.length === 0) return null;

  const [primary, ...rest] = rows;
  if (!primary) return null;

  const openRow = (row: ThreadDetailsPrRowItem, event: MouseEvent<HTMLElement>, isPrimary: boolean) => {
    if (row.summary && props.onOpenPullRequest) {
      props.onOpenPullRequest(row.summary);
      return;
    }
    if (isPrimary && props.onOpen) {
      props.onOpen(event);
      return;
    }
    if (row.url && props.onOpenLink) {
      props.onOpenLink(event, row.url);
      return;
    }
    props.onOpen?.(event);
  };

  const renderRow = (row: ThreadDetailsPrRowItem, isPrimary: boolean) => {
    const rowTitle = row.title ? `#${row.number} ${row.title}` : `#${row.number}`;
    const ariaLabel =
      isPrimary && typeof props.openAriaLabel === "string" && props.openAriaLabel.trim().length > 0
        ? props.openAriaLabel
        : webT("threadPr.openRowAria", { title: rowTitle, state: stateBadgeLabel(row.state) });
    return (
      <ThreadDetailsControl
        key={row.key}
        part="row"
        variant="ghost"
        size="sm"
        data-thread-details-pr-row={String(row.number)}
        aria-label={ariaLabel}
        {...(row.url
          ? pullRequestCardClickProps<HTMLElement>(row.url, (event) => openRow(row, event, isPrimary))
          : { onClick: (event: MouseEvent<HTMLElement>) => openRow(row, event, isPrimary) })}
      >
        <PrStateGlyph state={row.state} />
        <span className="min-w-0 flex-1 truncate text-left">
          <span className="font-mono text-xs text-muted-foreground">#{row.number}</span>
          {row.title ? <span className="ml-1.5 text-foreground/85">{row.title}</span> : null}
        </span>
        <span
          data-pr-state={row.state}
          className="shrink-0 rounded-md border border-border/70 px-1.5 py-px text-[10px] font-medium text-muted-foreground"
        >
          {stateBadgeLabel(row.state)}
        </span>
      </ThreadDetailsControl>
    );
  };

  return (
    <div data-thread-details-pr-rows="" className="flex flex-col">
      {renderRow(primary, true)}
      {expanded && rest.length > 0 ? (
        <div data-thread-details-pr-list="" className="flex flex-col">
          {rest.map((row) => renderRow(row, false))}
        </div>
      ) : null}
      {rest.length > 0 ? (
        <ThreadDetailsControl
          variant="ghost"
          size="sm"
          part="row"
          tone="muted"
          aria-expanded={expanded}
          onClick={() => setExpanded((prev) => !prev)}
        >
          {expanded ? (
            <ChevronUpIcon aria-hidden className="size-4 shrink-0" />
          ) : (
            <ChevronDownIcon aria-hidden className="size-4 shrink-0" />
          )}
          {expanded
            ? t("threadPr.showLess")
            : rest.length === 1
              ? t("threadPr.showMoreOne")
              : t("threadPr.showMoreOther", { count: rest.length })}
        </ThreadDetailsControl>
      ) : null}
    </div>
  );
}
