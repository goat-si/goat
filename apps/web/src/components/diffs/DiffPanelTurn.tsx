import type { EnvironmentId, RunId, ScopedThreadRef } from "@goat2/contracts";
import { useEffect } from "react";
import { relativeHeaderPaths } from "../../lib/relativeHeaderPaths";

import {
  type DiffPanelSelection,
  resolveToolCallDiffTarget,
  useDiffPanelStore,
} from "../../diffPanelStore";
import { useQuietThreadVisibleTurnItems } from "../../state/entities";
import { useTurnItemDetail } from "../../state/queries";
import { resolveDiffPanelTurn } from "../DiffPanel.logic";
import "../../i18n/groups/fileView.ts";
import { useWebT } from "../../i18n/index.ts";

const emptyStateClassName =
  "flex flex-1 items-center justify-center px-5 text-center text-xs text-secondary-label";

/** The server filters checkpoint whitespace, but the inline edit cache holds raw patches.
 * Apply the setting when parsing those patches locally. */
export function useDiffPanelTurn<T extends { readonly runId: RunId }>(input: {
  readonly threadRef: ScopedThreadRef | null;
  readonly workspaceRoot: string | undefined;
  readonly selection: DiffPanelSelection;
  readonly orderedSummaries: ReadonlyArray<T>;
  readonly environmentId: EnvironmentId | undefined;
  readonly ignoreWhitespace: boolean;
  readonly activeRunId: RunId | null | undefined;
  readonly latestRunId: RunId | null | undefined;
}) {
  const { threadRef, selection, orderedSummaries, environmentId } = input;
  const rest = resolveDiffPanelTurn({
    orderedSummaries,
    selectedRunId: selection.kind === "turn" ? selection.turnId : null,
    activeRunId: input.activeRunId,
    latestRunId: input.latestRunId,
  });
  const { awaitingCheckpoint } = rest;
  const toolCall = selection.kind === "tool-call" ? selection : null;
  const visibleItems = useQuietThreadVisibleTurnItems(toolCall ? threadRef : null);
  const source = toolCall ? resolveToolCallDiffTarget(toolCall, visibleItems) : null;

  useEffect(() => {
    if (!threadRef || selection.kind !== "turn" || awaitingCheckpoint) return;
    useDiffPanelStore.getState().reconcileTurnSelection(
      threadRef,
      orderedSummaries.map((summary) => summary.runId),
    );
  }, [awaitingCheckpoint, selection, orderedSummaries, threadRef]);

  const detail = useTurnItemDetail(
    source && environmentId
      ? {
          environmentId,
          threadId: source.threadId,
          itemId: source.itemId,
          revision: source.revision,
        }
      : null,
  );
  const item = detail.data?.item;
  const diff =
    item?.type === "file_change" ? relativeHeaderPaths(item.patch, input.workspaceRoot) : undefined;
  const edit =
    source === null
      ? null
      : {
          data: diff === undefined ? null : { diff },
          error: detail.error,
          isPending: detail.isPending,
          sectionId: `edit:${source.itemId}`,
          ignoreWhitespace: input.ignoreWhitespace,
        };
  return { ...rest, edit };
}

export function DiffPanelAwaitingCheckpoint({ runActive }: { readonly runActive: boolean }) {
  const t = useWebT();
  return (
    <div className={emptyStateClassName}>
      {runActive
        ? t("fileView.diff.turnRunning")
        : t("fileView.diff.noCheckpoint")}
    </div>
  );
}
