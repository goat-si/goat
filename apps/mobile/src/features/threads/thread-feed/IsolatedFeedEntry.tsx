import { resolveUserMessagePresentation } from "@goat2/client-runtime/user-message";
import type { MessageId, RunId } from "@goat2/contracts";
import { renderAssistantCitationsAsText } from "@goat2/shared/assistantCitations";
import { memo, type ReactNode } from "react";
import type { ThreadFeedRow } from "../pending-thread-feed";

const renderedAssistantCopyTextCache = new WeakMap<
  Extract<ThreadFeedRow, { readonly type: "message" }>["message"],
  string
>();

export function deriveMobileTurnCopyTextByTerminalId(
  presentedFeed: ReadonlyArray<ThreadFeedRow>,
  terminalAssistantMessageIds: ReadonlySet<string>,
): ReadonlyMap<string, string> {
  const segmentsByRunId = new Map<RunId, string[]>();
  const terminalIdByRunId = new Map<RunId, string>();
  for (const entry of presentedFeed) {
    if (entry.type !== "message" || entry.message.role !== "assistant" || !entry.message.runId) {
      continue;
    }
    let text = renderedAssistantCopyTextCache.get(entry.message);
    if (text === undefined) {
      text = renderAssistantCitationsAsText(
        resolveUserMessagePresentation(entry.message).text,
      ).trim();
      renderedAssistantCopyTextCache.set(entry.message, text);
    }
    if (text.length > 0) {
      const bucket = segmentsByRunId.get(entry.message.runId);
      if (bucket) {
        bucket.push(text);
      } else {
        segmentsByRunId.set(entry.message.runId, [text]);
      }
    }
    if (terminalAssistantMessageIds.has(entry.message.id)) {
      terminalIdByRunId.set(entry.message.runId, entry.message.id);
    }
  }
  const out = new Map<string, string>();
  for (const [runId, terminalId] of terminalIdByRunId) {
    const segments = segmentsByRunId.get(runId);
    if (segments && segments.length > 1) {
      out.set(terminalId, segments.join("\n\n"));
    }
  }
  return out;
}

/**
 * Derives the per-row primitive flags `IsolatedFeedEntry` compares so streaming deltas
 * (which produce fresh `props.feed` arrays and lookup Sets/Maps) never break `React.memo`
 * on unchanged historical rows.
 */
export function deriveIsolatedFeedRowProps(
  entry: ThreadFeedRow,
  lookups: {
    readonly failedRunIds: ReadonlySet<RunId>;
    readonly terminalAssistantMessageIds: ReadonlySet<string>;
    readonly turnCopyTextByTerminalId?: ReadonlyMap<string, string>;
    readonly compactionLabelsByEntryId: ReadonlyMap<
      string,
      { readonly title: string; readonly compacting: string }
    >;
    readonly unsettledTurnId?: RunId | null;
    readonly copiedRowId?: string | null;
    readonly dispatchingMessageId?: MessageId | null;
    readonly canEditPending?: boolean;
    readonly expandedWorkRows?: Readonly<Record<string, boolean>>;
  },
): {
  readonly isFailedRun: boolean;
  readonly isTerminalAssistantMessage: boolean;
  readonly turnCopyText: string | undefined;
  readonly compactionLabelTitle: string | undefined;
  readonly compactionLabelCompacting: string | undefined;
  readonly isUnsettledTurn: boolean;
  readonly copiedRowId: string | null;
  readonly isDispatchingPending: boolean;
  readonly canEditPending: boolean;
  readonly rowExpandedKey: string;
} {
  const isFailedRun =
    entry.type === "message" &&
    entry.message.runId !== null &&
    lookups.failedRunIds.has(entry.message.runId);
  const isTerminalAssistantMessage =
    entry.type === "message" &&
    entry.message.role === "assistant" &&
    lookups.terminalAssistantMessageIds.has(entry.message.id);
  const turnCopyText = isTerminalAssistantMessage
    ? lookups.turnCopyTextByTerminalId?.get(entry.message.id)
    : undefined;
  const compactionLabels =
    entry.type === "activity-group" ? lookups.compactionLabelsByEntryId.get(entry.id) : undefined;
  const unsettledTurnId = lookups.unsettledTurnId ?? null;
  const isUnsettledTurn =
    unsettledTurnId !== null &&
    ((entry.type === "message" && entry.message.runId === unsettledTurnId) ||
      (entry.type === "activity-group" && entry.runId === unsettledTurnId));
  const copiedCandidate = lookups.copiedRowId ?? null;
  const copiedRowId =
    copiedCandidate !== null &&
    entry.type === "activity-group" &&
    entry.activities.some((activity) => activity.id === copiedCandidate)
      ? copiedCandidate
      : null;
  const dispatchingMessageId = lookups.dispatchingMessageId ?? null;
  const isDispatchingPending =
    dispatchingMessageId !== null &&
    entry.type === "message" &&
    entry.pendingMessage?.messageId === dispatchingMessageId;
  const canEditPending =
    lookups.canEditPending === true &&
    entry.type === "message" &&
    entry.pendingMessage !== undefined;
  const expandedWorkRows = lookups.expandedWorkRows;
  let rowExpandedKey = "";
  if (expandedWorkRows !== undefined) {
    if (entry.type === "message") {
      const id = entry.message.id;
      const a = expandedWorkRows[`automation:${id}`] ? "1" : "";
      const b = expandedWorkRows[`agent:${id}`] ? "2" : "";
      const c = expandedWorkRows[`message:${id}`] ? "3" : "";
      const d = expandedWorkRows[`pr-watch:${id}`] ? "4" : "";
      let reports = "";
      const reportPrefix = `report:${id}:`;
      for (const [key, value] of Object.entries(expandedWorkRows)) {
        if (value && key.startsWith(reportPrefix)) {
          reports = reports ? `${reports},${key.slice(reportPrefix.length)}` : key.slice(reportPrefix.length);
        }
      }
      if (a || b || c || d || reports) {
        rowExpandedKey = reports ? `${a}${b}${c}${d}|${reports}` : `${a}${b}${c}${d}`;
      }
    } else if (entry.type === "activity-group") {
      if (expandedWorkRows[entry.id]) {
        rowExpandedKey = `group:${entry.id}`;
      }
      for (const activity of entry.activities) {
        if (expandedWorkRows[activity.id]) {
          rowExpandedKey = rowExpandedKey ? `${rowExpandedKey}\n${activity.id}` : activity.id;
        }
      }
    }
  }
  return {
    isFailedRun,
    isTerminalAssistantMessage,
    turnCopyText,
    compactionLabelTitle: compactionLabels?.title,
    compactionLabelCompacting: compactionLabels?.compacting,
    isUnsettledTurn,
    copiedRowId,
    isDispatchingPending,
    canEditPending,
    rowExpandedKey,
  };
}

/**
 * Isolates each timeline row during streaming deltas: unchanged historical rows skip re-render
 * while only the active streaming row (whose `entry` reference updates) re-renders.
 */
export const IsolatedFeedEntry = memo(
  function IsolatedFeedEntry(props: {
    readonly entry: ThreadFeedRow;
    readonly index: number;
    readonly appearanceKey: object;
    readonly isFailedRun: boolean;
    readonly isTerminalAssistantMessage: boolean;
    readonly turnCopyText?: string | undefined;
    readonly compactionLabelTitle: string | undefined;
    readonly compactionLabelCompacting: string | undefined;
    readonly isUnsettledTurn?: boolean;
    readonly copiedRowId?: string | null;
    readonly isDispatchingPending?: boolean;
    readonly canEditPending?: boolean;
    readonly rowExpandedKey?: string;
    readonly render: () => ReactNode;
  }) {
    return props.render();
  },
  (prev, next) =>
    prev.entry === next.entry &&
    prev.index === next.index &&
    prev.appearanceKey === next.appearanceKey &&
    prev.isFailedRun === next.isFailedRun &&
    prev.isTerminalAssistantMessage === next.isTerminalAssistantMessage &&
    prev.turnCopyText === next.turnCopyText &&
    prev.compactionLabelTitle === next.compactionLabelTitle &&
    prev.compactionLabelCompacting === next.compactionLabelCompacting &&
    prev.isUnsettledTurn === next.isUnsettledTurn &&
    prev.copiedRowId === next.copiedRowId &&
    prev.isDispatchingPending === next.isDispatchingPending &&
    prev.canEditPending === next.canEditPending &&
    prev.rowExpandedKey === next.rowExpandedKey,
);
