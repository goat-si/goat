import {
  environmentsReachableOnlyThroughHub,
  type ConnectionCatalogEntry,
} from "@goat2/client-runtime/connection";
import type { EnvironmentId } from "@goat2/contracts";

function joinLabels(labels: ReadonlyArray<string>): string {
  if (labels.length <= 1) return labels[0] ?? "";
  return `${labels.slice(0, -1).join(", ")} and ${labels[labels.length - 1]}`;
}

/**
 * What removing a hub also removes from this phone (GOAT 1 #3633, P0-02.2): every machine reached only through it goes
 * with its drafts and unsent messages. Null when nothing depends on the hub.
 */
export function hubDependentsNotice(
  entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>,
  hubEnvironmentId: EnvironmentId,
  hubLabel: string,
): string | null {
  const labels = environmentsReachableOnlyThroughHub(entries, hubEnvironmentId).map(
    (entry) => entry.target.label,
  );
  if (labels.length === 0) return null;
  const one = labels.length === 1;
  return `${joinLabels(labels)} ${one ? "is" : "are"} reached only through ${hubLabel}, so ${
    one ? "it goes" : "they go"
  } too, with ${one ? "its" : "their"} drafts and unsent messages.`;
}
