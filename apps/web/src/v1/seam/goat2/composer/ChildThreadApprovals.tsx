// Composer banner surfacing child/subagent threads waiting for user approval or input.
import type { ThreadCard } from "@goat2/contracts-rs";
import type { AgentEntry } from "../../../../agents/model.ts";
import { useWebT, webT } from "../../../../i18n/index.ts";

export interface ChildThreadApprovalEntry {
  readonly threadId: string;
  readonly title: string;
  readonly summary: string;
  readonly kind: string;
}

export interface ChildThreadApprovalsProps {
  readonly parentThreadId: string | null;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly agents?: ReadonlyArray<Pick<AgentEntry, "childThreadId" | "title" | "needsYou" | "summary">>;
  readonly onOpenThread: (threadId: string) => void;
}

function cardNeedsInput(card: ThreadCard): boolean {
  if (card.archivedAt) return false;
  return (
    card.status === "needs_you" ||
    card.needsYou !== undefined && card.needsYou !== null ||
    (card.openAsks ?? 0) > 0
  );
}

function defaultSummaryForKind(kind: string): string {
  switch (kind) {
    case "approval":
      return webT("childApprovals.summary.approval");
    case "question":
      return webT("childApprovals.summary.question");
    case "decision":
      return webT("childApprovals.summary.decision");
    case "signin":
      return webT("childApprovals.summary.signin");
    default:
      return webT("childApprovals.summary.default");
  }
}

function isChildOrLaunchedOf(card: ThreadCard, parentThreadId: string): boolean {
  if (card.id === parentThreadId) return false;
  return card.parent?.threadId === parentThreadId || card.launchedBy?.threadId === parentThreadId;
}

export function deriveChildThreadApprovals(
  parentThreadId: string | null,
  cards: Readonly<Record<string, ThreadCard>>,
  agents?: ReadonlyArray<Pick<AgentEntry, "childThreadId" | "title" | "needsYou" | "summary">>,
): ChildThreadApprovalEntry[] {
  if (!parentThreadId) return [];
  const entriesByThreadId = new Map<string, ChildThreadApprovalEntry>();
  const cardList = Object.values(cards)
    .filter((card) => isChildOrLaunchedOf(card, parentThreadId) && cardNeedsInput(card))
    .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt));

  for (const card of cardList) {
    const kind = card.needsYou?.kind ?? "approval";
    const summary = card.needsYou?.summary?.trim() || defaultSummaryForKind(kind);
    entriesByThreadId.set(card.id, {
      threadId: card.id,
      title: card.title.trim() || webT("childApprovals.defaultTitle"),
      summary,
      kind,
    });
  }

  if (agents) {
    for (const agent of agents) {
      if (!agent.needsYou || !agent.childThreadId) continue;
      if (entriesByThreadId.has(agent.childThreadId)) continue;
      const card = cards[agent.childThreadId];
      if (card?.archivedAt) continue;
      const kind = card?.needsYou?.kind ?? "approval";
      const summary =
        card?.needsYou?.summary?.trim() ||
        agent.summary?.trim() ||
        defaultSummaryForKind(kind);
      entriesByThreadId.set(agent.childThreadId, {
        threadId: agent.childThreadId,
        title: card?.title?.trim() || agent.title?.trim() || webT("childApprovals.defaultTitle"),
        summary,
        kind,
      });
    }
  }

  return Array.from(entriesByThreadId.values());
}

export function ChildThreadApprovals({
  parentThreadId,
  cards,
  agents,
  onOpenThread,
}: ChildThreadApprovalsProps) {
  const t = useWebT();
  const entries = deriveChildThreadApprovals(parentThreadId, cards, agents);
  if (entries.length === 0) return null;

  return (
    <section
      role="region"
      aria-label={t("childApprovals.regionAria")}
      data-child-thread-approvals=""
      className="flex flex-col gap-1.5 rounded-xl border border-border/80 bg-card/80 px-2.5 py-2 text-xs text-foreground"
    >
      <div className="flex items-center justify-between gap-2">
        <span className="inline-flex items-center gap-1.5 font-medium text-foreground/85">
          <span
            aria-hidden="true"
            className="inline-block size-1.5 shrink-0 rounded-full bg-warning"
          />
          {entries.length === 1
            ? t("childApprovals.waitingOne")
            : t("childApprovals.waitingOther", { count: entries.length })}
        </span>
      </div>
      <ul className="m-0 flex list-none flex-col gap-1 p-0">
        {entries.map((entry) => (
          <li
            key={entry.threadId}
            data-child-thread-approval={entry.threadId}
            className="flex min-w-0 items-center justify-between gap-2 rounded-lg border border-border/60 bg-background/80 px-2 py-1.5"
          >
            <div className="min-w-0 flex-1">
              <p className="truncate font-medium text-foreground">{entry.title}</p>
              <p className="truncate text-[11px] text-muted-foreground">{entry.summary}</p>
            </div>
            <button
              type="button"
              data-open-child-thread={entry.threadId}
              aria-label={t("childApprovals.openAria", { title: entry.title })}
              onClick={() => onOpenThread(entry.threadId)}
              className="inline-flex h-6 shrink-0 cursor-pointer items-center rounded-md border border-border bg-background px-2 text-[11px] font-medium text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              {t("childApprovals.open")}
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
