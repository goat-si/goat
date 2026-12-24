import { useState } from "react";
import type { ProjectCardPager, ProjectPageState } from "@goat2/client";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { SidebarThreadSortOrder } from "@goat2/contracts/settings";
import { projectSettledLaunchShelf } from "../components/sidebar/settledLaunchShelf.ts";
import { PAGE_STEP, PageControls, pageScope, pageWindow } from "./sidebarPaging.tsx";

const INITIAL = 10;

// v1 Sidebar.tsx:388-396,946-947 resets the shelf on scope change. A close also
// resets it here (owner 2026-12-05). Search temporarily hides it without a reset.
export function useSettledPaging({
  threads, fold, activeRootKey, projectScopeKey, scopedKeys, open, enabled, pages, pager, sort,
}: {
  threads: readonly EnvironmentThreadShell[];
  fold: Parameters<typeof projectSettledLaunchShelf<EnvironmentThreadShell>>[0]["fold"];
  activeRootKey: string | null;
  projectScopeKey: string | null;
  scopedKeys: ReadonlySet<string> | null;
  open: boolean;
  enabled: boolean;
  pages: readonly ProjectPageState[];
  pager: ProjectCardPager | undefined;
  sort: SidebarThreadSortOrder;
}) {
  const [tail, setTail] = useState({ scope: projectScopeKey, count: INITIAL });
  if (tail.scope !== projectScopeKey || (!open && tail.count !== INITIAL)) {
    setTail({ scope: projectScopeKey, count: INITIAL });
  }
  const count = tail.scope === projectScopeKey ? tail.count : INITIAL;
  const members = scopedKeys === null ? pages : pages.filter((page) => scopedKeys.has(pageScope(page)));
  const { unseen, needed } = pageWindow(enabled ? members : [], threads, count, sort);
  const shelf = projectSettledLaunchShelf({
    roots: threads, fold, all: threads, isListed: () => true, unloadedCount: () => unseen,
    visibleCount: count, routeKey: activeRootKey, expanded: open,
  });
  const hidden = shelf.count - shelf.visible.length;
  const controls = enabled && open && (hidden > 0 || count > INITIAL || needed.length > 0) ? (
    <PageControls
      pager={pager} needed={needed} sort={sort} hidden={hidden} expanded={count > INITIAL}
      more={() => setTail({ scope: projectScopeKey, count: count + PAGE_STEP })}
      less={() => setTail({ scope: projectScopeKey, count: INITIAL })}
    />
  ) : null;
  return { ...shelf, controls, needed: open ? needed : [] };
}
