import {
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2ProviderCapabilities,
} from "@goat2/contracts";


/**
 * The status a reply's badge names, if any: an interrupted reply says so wherever it sits in its
 * turn, and any other unfinished reply only in the meta row that closes the turn.
 */
export function assistantReplyStatusBadge(
  projectedItem: OrchestrationV2ProjectedTurnItem | undefined,
  inMetaRow: boolean,
): string | null {
  const status = projectedItem?.item.status;
  if (status === undefined || status === "completed") return null;
  return inMetaRow || status === "interrupted" ? status : null;
}

export function canForkProjectedAssistantItem(input: {
  readonly projectedItem: OrchestrationV2ProjectedTurnItem;
  readonly capabilities?: OrchestrationV2ProviderCapabilities | undefined;
}): boolean {
  const item = input.projectedItem.item;
  if (item.type !== "assistant_message" || item.runId === null || item.status !== "completed") {
    return false;
  }
  if (input.capabilities === undefined) {
    // Historical and inherited rows may outlive their provider-session record.
    // Keep the portable server-side fallback available when capability evidence
    // is absent; a known incapable provider is rejected below.
    return true;
  }
  const capabilities = input.capabilities;
  const canForkNatively =
    capabilities.threads.canForkThread &&
    capabilities.threads.canForkFromTurn &&
    capabilities.identity.nativeThreadIds === "strong";
  return canForkNatively || capabilities.context.supportsFullThreadHandoff;
}

