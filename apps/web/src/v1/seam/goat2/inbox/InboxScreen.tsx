// Lane F, gap G6: the needs-you inbox. GOAT 2 rule (owner 2026-11-29): the inbox is the list of what waits on
// the person and never the place to answer; opening an item lands on its thread with the needs-you dock open at the
// composer. The page uses v1's WorkspacePageContainer frame and each item renders the thread title, parent origin,
// request kind, summary, age, routing notes, and an explicit open-to-answer affordance, ordered by orderDecisionQueue.
import { useAtomValue } from "@effect/atom-react";
import { orderDecisionQueue, type DecisionItem } from "../../../packages/client-runtime/src/state/decisionInbox";
import { WorkspacePageContainer } from "../../../components/WorkspacePageContainer";
import { SidebarInset } from "../../../components/ui/sidebar";
import { CheckIcon, ChevronRightIcon } from "../../../components/solar";
import { decisionInbox } from "../../state/decisionInbox";
import { useThreadShell } from "../../state/entities";
import { DECISION_QUESTION_ID, RESEND_QUESTION_ID, SIGNIN_QUESTION_ID } from "../dock/requests";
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

const KIND_LABEL: Record<DecisionItem["kind"], string> = {
  approval: "Approval",
  user_input: "Question",
  decision: "Decision",
  handoff: "Approval",
};

// The dock carries a bot decision, a resend ask, and a sign-in ask as one-question inputs (seam goat2/dock/requests.ts).
const DOCK_QUESTION_LABEL: Record<string, string> = {
  [DECISION_QUESTION_ID]: "Decision",
  [RESEND_QUESTION_ID]: "Resend",
  [SIGNIN_QUESTION_ID]: "Sign-in",
};

function kindLabel(item: DecisionItem): string {
  if (item.kind === "user_input" && item.request.questions.length === 1) {
    const firstQuestion = item.request.questions[0];
    const label = firstQuestion ? DOCK_QUESTION_LABEL[firstQuestion.id] : undefined;
    if (label) return label;
  }
  return KIND_LABEL[item.kind];
}

function InboxLoadingSkeleton() {
  return (
    <div
      role="status"
      aria-label="Loading decisions"
      data-inbox-loading=""
      className="flex flex-col gap-1.5"
    >
      <span className="sr-only">Loading decisions...</span>
      {[0, 1, 2].map((row) => (
        <div
          key={row}
          aria-hidden="true"
          className="flex flex-col gap-2 rounded-xl border border-border/60 bg-card/40 px-3 py-2.5"
        >
          <div className="flex items-center justify-between gap-3">
            <div className="h-4 w-44 animate-pulse rounded bg-muted" />
            <div className="h-3 w-14 animate-pulse rounded bg-muted" />
          </div>
          <div className="flex items-center gap-2">
            <div className="h-4 w-16 animate-pulse rounded-md bg-muted" />
            <div className="h-4 w-64 max-w-full animate-pulse rounded bg-muted" />
          </div>
        </div>
      ))}
    </div>
  );
}

function InboxItem({ item, onOpen }: { readonly item: DecisionItem; readonly onOpen: () => void }) {
  const shell = useThreadShell(item.ref);
  const parentShell = useThreadShell(item.routing.parentRef ?? null);
  const parentTitle = parentShell?.title || item.routing.parentTitle;
  const title = shell?.title || item.routing.threadTitle || "Untitled thread";
  const label = kindLabel(item);
  const summary = itemSummary(item);

  return (
    <li className="list-none">
      <button
        type="button"
        data-inbox-item={item.id}
        onClick={onOpen}
        aria-label={`${title}: ${label}, ${summary}. Open the thread to answer.`}
        className="group flex w-full min-w-0 cursor-pointer flex-col gap-1.5 rounded-xl border border-transparent px-3 py-2.5 text-left wrap-anywhere transition-colors hover:border-border/70 hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span className="flex min-w-0 items-baseline justify-between gap-3">
          <span className="truncate text-sm font-medium text-foreground">{title}</span>
          <span className="flex shrink-0 items-center gap-2">
            <time dateTime={item.createdAt} className="text-xs text-muted-foreground tabular-nums">
              {decisionAge(item.createdAt)}
            </time>
            <span className="inline-flex items-center gap-0.5 text-xs text-muted-foreground transition-colors group-hover:text-foreground">
              <span>Open</span>
              <ChevronRightIcon className="size-3.5" aria-hidden />
            </span>
          </span>
        </span>
        {parentTitle ? (
          <span className="text-xs text-muted-foreground">Asked by an agent in {parentTitle}</span>
        ) : null}
        <span className="flex min-w-0 items-baseline gap-2 text-sm text-foreground/90">
          <span className="shrink-0 rounded-md border border-border/80 bg-muted/40 px-1.5 py-px text-2xs font-medium text-muted-foreground">
            {label}
          </span>
          <span className="min-w-0 flex-1 truncate">{summary}</span>
        </span>
        {item.routing.routedTo === "parent" ? (
          <span className="text-xs text-muted-foreground">
            {parentTitle || "Its parent agent"} is handling this first. You can still answer.
          </span>
        ) : null}
        {item.routing.escalation ? (
          <span className="text-xs text-muted-foreground">
            Handed to you by {item.routing.escalation.by}: {item.routing.escalation.reason}
          </span>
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
          <main className="min-h-0 flex-1 overflow-y-auto">
            <WorkspacePageContainer>
              <h1 className="sr-only">Inbox</h1>
              <div className="mb-3 flex items-baseline justify-between gap-3">
                <p className="text-sm text-muted-foreground">
                  Pending questions, approvals and decisions from threads.
                </p>
                {items.length > 0 ? (
                  <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                    {items.length} {items.length === 1 ? "item" : "items"}
                  </span>
                ) : null}
              </div>
              {snapshot.isLoading ? <InboxLoadingSkeleton /> : null}
              {items.length > 0 ? (
                <ul aria-label="Waiting on you" className="flex flex-col gap-1">
                  {items.map((item) => (
                    <InboxItem
                      key={item.id}
                      item={item}
                      onOpen={() => onOpenThread(item.ref.threadId)}
                    />
                  ))}
                </ul>
              ) : !snapshot.isLoading ? (
                <div
                  role="status"
                  data-inbox-empty=""
                  className="flex items-start gap-3 rounded-xl border border-border/70 bg-card/40 px-4 py-4 text-left"
                >
                  <span className="mt-0.5 inline-flex size-6 shrink-0 items-center justify-center rounded-full border border-border/80 bg-background text-muted-foreground">
                    <CheckIcon className="size-3.5" aria-hidden />
                  </span>
                  <div className="min-w-0 flex-1">
                    <p className="text-sm font-medium text-foreground">All caught up</p>
                    <p className="mt-0.5 text-xs text-muted-foreground">
                      No pending thread requests on connected environments. Open any waiting thread here whenever an agent needs approval, input, or sign-in.
                    </p>
                  </div>
                </div>
              ) : null}
            </WorkspacePageContainer>
          </main>
        </div>
      </SidebarInset>
    </div>
  );
}

/** v1's inbox summary: count = waiting on the person, total = everything listed. */
export function useInboxSummary(): { readonly count: number; readonly total: number } {
  const { count, total } = useAtomValue(decisionInbox.summaryAtom);
  return { count, total };
}
