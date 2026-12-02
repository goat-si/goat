// Lightweight inbox summary hook kept separate from InboxScreen so @v1/surfaces can read the rail badge
// count without statically bundling the full InboxScreen surface into the cold entry chunk.
import { useAtomValue } from "@effect/atom-react";
import { decisionInbox } from "../../state/decisionInbox";

/** v1's inbox summary: count = waiting on the person, total = everything listed. */
export function useInboxSummary(): { readonly count: number; readonly total: number } {
  const { count, total } = useAtomValue(decisionInbox.summaryAtom);
  return { count, total };
}
