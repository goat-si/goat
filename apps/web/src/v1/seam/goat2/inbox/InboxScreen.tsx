// Lane F, gap G6 (structure/71): the needs-you inbox. GOAT 2 rule (structure/71 top, structure/70; owner 2026-11-29): the
// inbox is the list of what waits on the person and never the place to answer; opening an item lands on its thread
// with the needs-you dock open at the composer. So the page is v1's decision inbox page frame and copy
// (components/decisions/DecisionInbox.tsx:80-145, WorkspacePageHeader / WorkspacePageContainer) and each item uses the
// header lines of v1's decision card (DecisionInbox.tsx:211-247: thread title, "Asked by an agent in", age, the
// parent-routing and escalation notes), listed in v1's order (orderDecisionQueue: the person's first, oldest first);
// v1's answer forms (DecisionCard's forms, useDecisionInbox) stay lifted but are not mounted. The items are v1's
// (decisionInbox.itemsAtom). v1 sizes the page to the window (h-dvh); inbox.css sizes it to the workspace frame.
// The thread sidebar's row is v1's DecisionInboxSidebarRow, first in the list as v1 has it (Sidebar.tsx:3131), inside a v1
// SidebarProvider (as SettingsNavFrame does); its
// /decisions link opens the inbox through the GOAT 2 navigator. The rail count is v1's summary count.
import { useAtomValue } from "@effect/atom-react";
import { orderDecisionQueue, type DecisionItem } from "@goat/client-runtime/state/decision-inbox";
import { isElectron } from "../../../env";
import { DecisionInboxSidebarRow } from "../../../components/decisions/DecisionInboxSidebarRow";
import { WorkspacePageContainer } from "../../../components/WorkspacePageContainer";
import { WorkspacePageHeader } from "../../../components/WorkspacePageHeader";
import { SidebarInset, SidebarProvider } from "../../../components/ui/sidebar";
import { decisionInbox } from "../../state/decisionInbox";
import { useThreadShell } from "../../state/entities";
import { DECISION_QUESTION_ID, RESEND_QUESTION_ID } from "../dock/requests";
import "./inbox.css";

// v1 DecisionInbox.tsx:155-163 (decisionAge), verbatim.
function decisionAge(createdAt: string) {
  const timestamp = Date.parse(createdAt);
  if (!Number.isFinite(timestamp)) return "Unknown age";
  const minutes = Math.max(0, Math.floor((Date.now() - timestamp) / 60000));
  if (minutes === 0) return "Just now";
  if (minutes < 60) return `${minutes} min ago`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)} hr ago`;
  return `${Math.floor(minutes / 1440)} days ago`;
}

/** What the item asks, in one line: the approval's detail, the first question, a decision's title. */
function itemSummary(item: DecisionItem): string {
  if (item.kind === "approval") return item.request.detail ?? item.request.reason ?? "Approval";
  // A bot decision's question carries its context after a blank line; the list shows the first line.
  if (item.kind === "user_input") return item.request.questions[0]?.question.split("\n")[0] ?? "Question";
  if (item.kind === "decision") return item.decision.title;
  return "Approval";
}
const KIND_LABEL: Record<DecisionItem["kind"], string> = { approval: "Approval", user_input: "Question", decision: "Decision", handoff: "Approval" };
// The dock carries a bot decision, a resend ask and a sign-in ask as one-question inputs (seam goat2/dock/requests.ts).
const DOCK_QUESTION_LABEL: Record<string, string> = { [DECISION_QUESTION_ID]: "Decision", [RESEND_QUESTION_ID]: "Resend", signin: "Sign-in" };
function kindLabel(item: DecisionItem): string {
  if (item.kind === "user_input" && item.request.questions.length === 1) {
    const label = DOCK_QUESTION_LABEL[item.request.questions[0]!.id];
    if (label) return label;
  }
  return KIND_LABEL[item.kind];
}

function InboxItem({ item, onOpen }: { readonly item: DecisionItem; readonly onOpen: () => void }) {
  const shell = useThreadShell(item.ref);
  const parentShell = useThreadShell(item.routing.parentRef ?? null);
  const parentTitle = parentShell?.title || item.routing.parentTitle;
  const title = shell?.title || item.routing.threadTitle || "Untitled thread";
  return (
    <li className="list-none">
      <button
        type="button"
        data-inbox-item={item.id}
        onClick={onOpen}
        aria-label={`${title}: ${kindLabel(item)}, ${itemSummary(item)}. Open the thread to answer.`}
        className="flex w-full min-w-0 flex-col gap-1 rounded-xl px-3 py-2.5 text-left wrap-anywhere hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span className="flex min-w-0 items-baseline justify-between gap-3">
          <span className="truncate text-sm font-medium">{title}</span>
          <time dateTime={item.createdAt} className="shrink-0 text-xs text-muted-foreground">{decisionAge(item.createdAt)}</time>
        </span>
        {parentTitle ? <span className="text-sm text-muted-foreground">Asked by an agent in {parentTitle}</span> : null}
        <span className="text-sm"><span className="text-muted-foreground">{kindLabel(item)} · </span>{itemSummary(item)}</span>
        {item.routing.routedTo === "parent" ? (
          <span className="text-sm text-muted-foreground">{parentTitle || "Its parent agent"} is handling this first. You can still answer.</span>
        ) : null}
        {item.routing.escalation ? (
          <span className="text-sm text-muted-foreground">Handed to you by {item.routing.escalation.by}: {item.routing.escalation.reason}</span>
        ) : null}
      </button>
    </li>
  );
}

export function InboxScreen({ onOpenThread }: { readonly onOpenThread: (threadId: string) => void }) {
  const snapshot = useAtomValue(decisionInbox.itemsAtom);
  const items = orderDecisionQueue(snapshot.items, []);
  return (
    <div data-goat2-inbox="" className="flex h-full min-h-0 flex-1 flex-col">
      <SidebarInset>
        <div className="flex h-dvh min-h-0 flex-col overflow-hidden">
          <WorkspacePageHeader electron={isElectron}>
            <h1>Decisions</h1>
          </WorkspacePageHeader>
          <main className="min-h-0 flex-1 overflow-y-auto">
            <WorkspacePageContainer>
              <p className="text-sm text-muted-foreground">Pending questions, approvals and decisions from threads.</p>
              {snapshot.isLoading ? <p role="status">Loading decisions…</p> : null}
              {items.length > 0 ? (
                <ul aria-label="Waiting on you" className="flex flex-col gap-1">
                  {items.map((item) => <InboxItem key={item.id} item={item} onOpen={() => onOpenThread(item.ref.threadId)} />)}
                </ul>
              ) : !snapshot.isLoading ? (
                <p role="status">All caught up. No pending thread requests on connected environments.</p>
              ) : null}
            </WorkspacePageContainer>
          </main>
        </div>
      </SidebarInset>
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
