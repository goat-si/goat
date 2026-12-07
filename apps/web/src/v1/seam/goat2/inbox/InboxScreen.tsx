// Master-Detail Inbox surface: unified Left Sidebar (search, Waiting (N), category filters, 2-line rows)
// paired with the Main Floating Detail Well where Decisions, Approvals, and Questions are rendered and
// interactively answered inline via the real host commands, with direct "Open thread" jump.
import { useState } from "react";
import { useAtomValue } from "@effect/atom-react";
import { skipDecisionItem } from "../../../packages/client-runtime/src/state/decisionInbox";
import { decisionInbox } from "../../state/decisionInbox";
import { InboxDetail } from "./InboxDecisionDetail";
import { InboxSidebar } from "./InboxSidebar";
import type { InboxFilter } from "./inboxModel";
import "./inbox.css";

export { InboxSidebar } from "./InboxSidebar";
export { InboxDetail } from "./InboxDecisionDetail";
export type { InboxFilter } from "./inboxModel";

export function InboxScreen({
  onOpenThread,
  onOpenComputerUseSettings,
}: {
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenComputerUseSettings?: () => void;
}) {
  const snapshot = useAtomValue(decisionInbox.itemsAtom);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<InboxFilter>("all");
  const [skipOrder, setSkipOrder] = useState<ReadonlyArray<string>>([]);

  const handleSkipItem = (id: string) => {
    setSkipOrder((prev) => skipDecisionItem(snapshot.items, prev, id));
  };

  return (
    <div data-goat2-inbox="">
      <div className="goat2-inbox-split">
        <div className="goat2-inbox-split-sidebar">
          <InboxSidebar
            selectedKey={selectedKey}
            onSelectKey={setSelectedKey}
            query={query}
            onQueryChange={setQuery}
            filter={filter}
            onFilterChange={setFilter}
            skipOrder={skipOrder}
          />
        </div>
        <div className="goat2-inbox-split-detail">
          <InboxDetail
            selectedKey={selectedKey}
            onSelectKey={setSelectedKey}
            query={query}
            filter={filter}
            onClearFilters={() => {
              setQuery("");
              setFilter("all");
            }}
            skipOrder={skipOrder}
            onSkipItem={handleSkipItem}
            onOpenThread={onOpenThread}
            {...(onOpenComputerUseSettings ? { onOpenComputerUseSettings } : {})}
          />
        </div>
      </div>
    </div>
  );
}

/** v1's inbox summary: count = waiting on the person, total = everything listed. */
export function useInboxSummary(): { readonly count: number; readonly total: number } {
  const { count, total } = useAtomValue(decisionInbox.summaryAtom);
  return { count, total };
}
