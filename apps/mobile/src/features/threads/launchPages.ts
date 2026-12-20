import { encodeRemoteMachineThreadId, type ProjectCardPager, type ProjectPageState } from "@goat2/client";
import { ThreadId, type EnvironmentId } from "@goat2/contracts";

import { scopedThreadKey } from "../../lib/scopedEntities";
import type { RustLauncherCardSummary } from "../../persistence/rustShellStore";
import { THREAD_LIST_V2_LAUNCH_PAGE, type ThreadListV2LaunchMarker } from "./threadListV2LaunchFold";

export interface LaunchPageSource {
  readonly id: EnvironmentId;
  readonly pager: ProjectCardPager;
  /** The launch pages of the pager (getLaunchSnapshot). */
  readonly launches: readonly ProjectPageState[];
}

export interface LaunchPageTarget {
  readonly pager: ProjectCardPager;
  readonly threadId: string;
  readonly nodeId: string | undefined;
  readonly before: string | null;
  readonly loading: boolean;
  readonly failed: boolean;
}

/** The launch pages of every source, by launcher row key: the count the host holds back, total count, and where to read more. */
export function launchPagesByRowKey(sources: readonly LaunchPageSource[]): {
  readonly unsent: ReadonlyMap<string, number>;
  readonly totals: ReadonlyMap<string, number>;
  readonly targets: ReadonlyMap<string, LaunchPageTarget>;
} {
  const unsent = new Map<string, number>();
  const totals = new Map<string, number>();
  const targets = new Map<string, LaunchPageTarget>();
  for (const { id, pager, launches } of sources) {
    for (const page of launches) {
      const threadId = page.parentThreadId;
      if (threadId === undefined || page.remaining <= 0) continue;
      const rowKey = scopedThreadKey(id, ThreadId.make(page.nodeId ? encodeRemoteMachineThreadId(page.nodeId, threadId) : threadId));
      unsent.set(rowKey, page.remaining);
      totals.set(rowKey, page.totalCount);
      targets.set(rowKey, {
        pager,
        threadId,
        nodeId: page.nodeId,
        before: page.before,
        loading: page.loading,
        failed: page.failed,
      });
    }
  }
  return { unsent, totals, targets };
}

/** Transports whose launchers still hold back threads (on \`nodeId\` only, when the list shows one machine). Their title
 * search goes unscoped: a held-back thread can sit in any project. */
export function launchHeldSources(sources: readonly LaunchPageSource[], nodeId: string | null | undefined, oneMachine: boolean): ReadonlySet<EnvironmentId> {
  return new Set(sources.flatMap(({ id, launches }) =>
    launches.some((page) => page.remaining > 0 && (!oneMachine || page.nodeId === nodeId)) ? [id] : []));
}

/** Opening a group lists a page: read more from the host while fewer than a page are available locally (in JS or SQLite). */
export function opensWithLaunchRead(
  loaded: number | undefined,
  sqliteTotal?: number | undefined,
): boolean {
  return Math.max(loaded ?? 0, sqliteTotal ?? 0) < THREAD_LIST_V2_LAUNCH_PAGE;
}

/** Already-expanded groups (saved preference or deep-linked route) that still hold fewer than one page locally. */
export function expandedGroupsNeedingInitialRead(
  markers: readonly ThreadListV2LaunchMarker[] | undefined,
  targets: ReadonlyMap<string, LaunchPageTarget>,
  launcherRollup?: ReadonlyMap<string, RustLauncherCardSummary> | null,
): ReadonlyArray<{ readonly rowKey: string; readonly target: LaunchPageTarget }> {
  if (!markers || markers.length === 0 || targets.size === 0) return [];
  const pending: Array<{ readonly rowKey: string; readonly target: LaunchPageTarget }> = [];
  for (const { entry } of markers) {
    const sqliteTotal = launcherRollup?.get(entry.parentKey)?.totalCards;
    if (
      entry.kind !== "launch-group" ||
      !entry.expanded ||
      !opensWithLaunchRead(entry.loaded, sqliteTotal)
    ) {
      continue;
    }
    const target = targets.get(entry.parentKey);
    if (target === undefined || target.loading || target.failed) continue;
    pending.push({ rowKey: entry.parentKey, target });
  }
  return pending;
}
