import { encodeRemoteMachineThreadId, type ProjectCardPager, type ProjectPageState } from "@goat2/client";
import { ThreadId, type EnvironmentId } from "@goat2/contracts";

import { scopedThreadKey } from "../../lib/scopedEntities";

export interface LaunchPageSource {
  readonly id: EnvironmentId;
  readonly pager: ProjectCardPager;
  readonly pages: readonly ProjectPageState[];
}

export interface LaunchPageTarget {
  readonly pager: ProjectCardPager;
  readonly threadId: string;
  readonly nodeId: string | undefined;
}

/** The launch pages of every source, by launcher row key: the count the host holds back and where to read more. */
export function launchPagesByRowKey(sources: readonly LaunchPageSource[]): {
  readonly unsent: ReadonlyMap<string, number>;
  readonly targets: ReadonlyMap<string, LaunchPageTarget>;
} {
  const unsent = new Map<string, number>();
  const targets = new Map<string, LaunchPageTarget>();
  for (const { id, pager, pages } of sources) {
    for (const page of pages) {
      const threadId = page.parentThreadId;
      if (threadId === undefined || page.remaining <= 0) continue;
      const rowKey = scopedThreadKey(id, ThreadId.make(page.nodeId ? encodeRemoteMachineThreadId(page.nodeId, threadId) : threadId));
      unsent.set(rowKey, page.remaining);
      targets.set(rowKey, { pager, threadId, nodeId: page.nodeId });
    }
  }
  return { unsent, targets };
}
