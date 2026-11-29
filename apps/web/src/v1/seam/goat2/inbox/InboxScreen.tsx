// Lane F, gap G6 (structure/71): v1's decision inbox in GOAT 2. The page is v1's DecisionInbox (components/decisions,
// verbatim) under GOAT 2's 40px top bar; v1 sizes it to the window (h-dvh, DecisionInbox.tsx:82), so inbox.css sizes it to
// the workspace frame instead. The thread sidebar's row is v1's DecisionInboxSidebarRow inside a v1 SidebarProvider (as
// SettingsNavFrame does), since GOAT 2's thread sidebar has no v1 SidebarProvider; it links to /decisions, which the
// GOAT 2 navigator opens as the inbox. The rail count is v1's summary count (decisionInbox.summaryAtom).
import { useAtomValue } from "@effect/atom-react";
import { DecisionInbox } from "../../../components/decisions/DecisionInbox";
import { DecisionInboxSidebarRow } from "../../../components/decisions/DecisionInboxSidebarRow";
import { SidebarProvider } from "../../../components/ui/sidebar";
import { decisionInbox } from "../../state/decisionInbox";
import "./inbox.css";

export function InboxScreen() {
  return (
    <div data-goat2-inbox="" className="flex h-full min-h-0 flex-1 flex-col">
      <DecisionInbox />
    </div>
  );
}

export function InboxSidebarRow() {
  return (
    <SidebarProvider className="min-h-0 w-auto">
      <ul role="presentation" className="w-full px-2 pb-1">
        <DecisionInboxSidebarRow />
      </ul>
    </SidebarProvider>
  );
}

/** v1's inbox summary: count = waiting on the person, total = everything listed. */
export function useInboxSummary(): { readonly count: number; readonly total: number } {
  const { count, total } = useAtomValue(decisionInbox.summaryAtom);
  return { count, total };
}
