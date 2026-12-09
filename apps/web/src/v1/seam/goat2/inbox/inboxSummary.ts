// The rail's inbox badge count (P4-C entry split): read at boot, so it stays out of the deferred InboxScreen chunk.
import { useAtomValue } from "@effect/atom-react";
import { decisionInbox } from "../../state/decisionInbox";

export function useInboxSummary(): { readonly count: number; readonly total: number } {
  const { count, total } = useAtomValue(decisionInbox.summaryAtom);
  return { count, total };
}
