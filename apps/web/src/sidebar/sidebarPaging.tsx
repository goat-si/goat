import type { ProjectCardPager, ProjectPageState } from "@goat2/client";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { SidebarThreadSortOrder } from "@goat2/contracts/settings";
import { useEffect, useState, useSyncExternalStore } from "react";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useWebT } from "../i18n/index.ts";

export const PAGE_STEP = 20;
const EMPTY: readonly ProjectPageState[] = [];
const noPages = () => EMPTY;
const noSubscribe = () => () => {};

export function useSidebarPages(pager?: ProjectCardPager) {
  return useSyncExternalStore(pager?.subscribe ?? noSubscribe, pager?.getSnapshot ?? noPages, noPages);
}

/** The launch pages (launch_pages/1): the quiet launched threads each launcher holds back. */
export function useSidebarLaunchPages(pager?: ProjectCardPager) {
  return useSyncExternalStore(pager?.subscribe ?? noSubscribe, pager?.getLaunchSnapshot ?? noPages, noPages);
}

// The list owns these increments so replacing the project view with search results doesn't lose a page.
type Bucket = { readonly key: string; readonly aliasKeys?: readonly string[] | undefined };
const keys = (bucket: Bucket) => [bucket.key, ...(bucket.aliasKeys ?? [])];
export function useProjectBudgets() {
  const [increments, setIncrements] = useState<ReadonlyMap<string, number>>(() => new Map());
  const extra = (bucket: Bucket) => keys(bucket).reduce((max, key) => Math.max(max, increments.get(key) ?? 0), 0);
  function more(bucket: Bucket) {
    const value = extra(bucket) + PAGE_STEP;
    setIncrements((old) => {
      const next = new Map(old);
      for (const key of keys(bucket)) next.set(key, value);
      return next;
    });
  }
  function reset(buckets: readonly Bucket[]) {
    setIncrements((old) => {
      if (!old.size) return old;
      const next = new Map(old);
      for (const bucket of buckets) for (const key of keys(bucket)) next.delete(key);
      return next;
    });
  }
  return { extra, more, reset };
}

export function pageScope(page: ProjectPageState) {
  return (page.nodeId ?? GOAT2_ENVIRONMENT_ID) + ":" + page.projectId;
}
export function threadScope(thread: EnvironmentThreadShell) {
  return thread.environmentId + ":" + thread.projectId;
}

// A merged group needs K from EACH member. A search or selection can materialize rows beyond
// the cursor. Such rows reduce the unseen total without advancing the ordered prefix.
export function pageWindow(
  pages: readonly ProjectPageState[],
  ordinary: readonly EnvironmentThreadShell[],
  budget: number,
  sort: SidebarThreadSortOrder,
  sectioned: readonly EnvironmentThreadShell[] = [],
) {
  let unseen = 0;
  const needed: ProjectPageState[] = [];
  if (pages.length) {
    const counts = (rows: readonly EnvironmentThreadShell[]) => {
      const result = new Map<string, number>();
      for (const row of rows) {
        const key = threadScope(row);
        result.set(key, (result.get(key) ?? 0) + 1);
      }
      return result;
    };
    const loaded = counts(ordinary);
    const excluded = counts(sectioned);
    for (const page of pages) {
      if (page.remaining <= 0) continue;
      const key = pageScope(page);
      const skip = excluded.get(key) ?? 0;
      const known = (loaded.get(key) ?? 0) + skip;
      unseen += Math.max(0, Math.min(page.remaining, page.totalCount - known));
      if (page.sort !== sort || page.totalCount - page.remaining < budget + skip) needed.push(page);
    }
  }
  return { unseen, needed };
}

type PagingProps = {
  pager: ProjectCardPager | undefined;
  needed: readonly ProjectPageState[];
  sort: SidebarThreadSortOrder;
};

// Run outside the virtualized rows. Only an uncovered, open window can request another page.
// Failed cursors wait for an explicit retry. The pager serializes requests per member.
export function FillWindow({ pager, needed, sort }: PagingProps) {
  // ratchet-allow react-effect-hooks -- sync committed open sidebar windows with their host card subscriptions
  useEffect(() => {
    if (!pager?.supported) return;
    for (const page of needed) {
      if (!page.loading && !page.failed) void pager.next(page, sort);
    }
  }, [pager, needed, sort]);
  return null;
}

export const pageButtonClass = "flex min-h-7 w-full cursor-pointer flex-wrap items-center justify-between gap-x-1 rounded-md px-2 text-left text-xs text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70 disabled:cursor-not-allowed disabled:opacity-50";

export function PageControls({ pager, needed, sort, project, hidden, expanded, more, less }: PagingProps & {
  project?: string;
  hidden: number;
  expanded: boolean;
  more: () => void;
  less: () => void;
}) {
  const t = useWebT();
  const failed = needed.filter((page) => page.failed);
  const loading = needed.some((page) => page.loading || !page.failed);
  const retry = () => { for (const page of failed) void pager?.next(page, sort); };
  const shelf = project === undefined;
  return (
    <>
      {hidden > 0 || needed.length > 0 ? (
        <li className="mx-0.5 list-none" data-thread-selection-safe="">
          <button
            type="button" className={pageButtonClass}
            data-project-show-more={project}
            data-sidebar-row={shelf ? "settled:more" : undefined}
            data-sidebar-parent={shelf ? "shelf:settled" : undefined}
            aria-live="polite" aria-busy={loading} disabled={loading}
            onClick={failed.length ? retry : more}
          >
            <span>{loading ? t("sidebar.projects.loading") : failed.length ? t("sidebar.projects.retry")
              : t("sidebar.projects.showMore", { count: Math.min(hidden, PAGE_STEP) })}</span>
            {hidden > PAGE_STEP ? <span className="tabular-nums">{t("sidebar.projects.remaining", { count: hidden })}</span> : null}
          </button>
        </li>
      ) : null}
      {expanded ? (
        <li className="mx-0.5 list-none" data-thread-selection-safe="">
          <button
            type="button" className={pageButtonClass}
            data-project-show-less={project}
            data-sidebar-row={shelf ? "settled:less" : undefined}
            data-sidebar-parent={shelf ? "shelf:settled" : undefined}
            onClick={less}
          >
            {t("sidebar.projects.showLess")}
          </button>
        </li>
      ) : null}
    </>
  );
}
