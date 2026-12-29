import { parseScopedThreadKey } from "@goat2/client/runtime/environment/scoped";
import type { RunId } from "@goat2/contracts";
import { use, useEffect, useEffectEvent, useState } from "react";

import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { TimelineRowCtx } from "./timelineRowContext";
import "../../i18n/groups/threadView.ts";
import { useWebT } from "../../i18n/index.ts";


type HostFoldRow = {
  readonly expanded: boolean;
  readonly runId?: RunId;
  readonly hostFold?: { readonly loading: boolean; readonly error: string | null } | undefined;
};

/** Restored folds also need work omitted by foldSettledTurns.
 * Keep hover prefetch failures quiet until expansion and retry on click. */
function useHostFoldLoading(row: HostFoldRow, onToggle: () => void) {
  const t = useWebT();
  const ctx = use(TimelineRowCtx);
  const hostFold = row.hostFold;
  const failed = hostFold !== undefined && hostFold.error !== null;
  const wantsLoad = row.expanded && hostFold !== undefined && !hostFold.loading && !failed;
  const load = () => {
    if (row.runId !== undefined) ctx.onExpandHostFoldedTurn?.(row.runId);
  };
  const loadOnExpand = useEffectEvent(load);
  // oxlint-disable-next-line goat/react-effect-budget -- An opened host-folded turn (restored disclosures too) loads its omitted work.
  useEffect(() => {
    if (wantsLoad) loadOnExpand();
  }, [wantsLoad]);
  const toggle = () => {
    if (!failed || !row.expanded) onToggle();
    if (failed) load();
  };
  return {
    loading: row.expanded && hostFold !== undefined && !failed,
    error: failed && row.expanded ? t("threadView.workLoadFailed") : null,
    toggle,
  };
}

export function useDeferredWorkLoading(
  row: {
    expanded: boolean;
    deferredWorkItemIds?: ReadonlyArray<string>;
    runId?: RunId;
    hostFold?: { readonly loading: boolean; readonly error: string | null } | undefined;
  },
  onToggle: () => void,
) {
  const t = useWebT();
  const ctx = use(TimelineRowCtx);
  const hostFolded = useHostFoldLoading(row, onToggle);
  const loadWork = useAtomCommand(threadEnvironment.loadEarlierHistory, { reportFailure: false });
  const ref = parseScopedThreadKey(ctx.routeThreadKey);
  const environmentId = ref?.environmentId;
  const threadId = ref?.threadId;
  const anchorsKey = row.deferredWorkItemIds?.join("\n") ?? "";
  const [failed, setFailed] = useState(false);
  const load = () => {
    if (!anchorsKey || environmentId === undefined || threadId === undefined) return;
    void Promise.all(
      anchorsKey
        .split("\n")
        .map((workAnchorId) => loadWork({ environmentId, input: { threadId, workAnchorId } })),
    ).then((results) =>
      setFailed(
        results.some((result) => result._tag === "Failure" || result.value._tag === "error"),
      ),
    );
  };
  const loadOnExpand = useEffectEvent(load);
  // oxlint-disable-next-line goat/react-effect-budget -- Restored expanded folds load their deferred server history on mount.
  useEffect(() => {
    if (row.expanded && anchorsKey && environmentId && threadId) loadOnExpand();
  }, [row.expanded, anchorsKey, environmentId, threadId]);
  const error = anchorsKey && failed ? t("threadView.workLoadFailed") : null;
  const loading = ref !== null && row.expanded && anchorsKey !== "" && !failed;
  const toggle = () => {
    setFailed(false);
    if (error && row.expanded) load();
    else onToggle();
  };

  return row.hostFold ? hostFolded : { loading, error, toggle };
}
