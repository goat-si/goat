// Lane F, gap G6: the needs-you inbox. GOAT 2 rule (owner 2026-11-29): the inbox is the list of what waits on
// the person and never the place to answer; opening an item lands on its thread with the needs-you dock open at the
// composer. The page uses v1's WorkspacePageContainer frame and each item renders the thread title, parent origin,
// request kind, summary, age, routing notes, and an explicit open-to-answer affordance, ordered by orderDecisionQueue.
import { useAtomValue } from "@effect/atom-react";
import { orderDecisionQueue, type DecisionItem } from "../../../packages/client-runtime/src/state/decisionInbox";
import { WorkspacePageContainer } from "../../../components/WorkspacePageContainer";
import { SidebarInset } from "../../../components/ui/sidebar";
import { CheckIcon, ChevronRightIcon } from "../../../components/solar";
import { useWebT, type WebTranslationKey } from "../../../../i18n/index.ts";
import { decisionInbox } from "../../state/decisionInbox";
import { useThreadShell } from "../../state/entities";
import { hostInboxMachineForThread, inboxCardRows, type InboxCardRow } from "./feed";
import { inboxSourceAtom } from "./source";
import {
  DECISION_QUESTION_ID,
  HANDOFF_QUESTION_ID,
  RESEND_QUESTION_ID,
  SECRET_QUESTION_ID,
  SIGNIN_QUESTION_ID,
} from "../dock/requests";
import "./inbox.css";

type WebTranslate = (key: WebTranslationKey, vars?: Readonly<Record<string, string | number>>) => string;

function decisionAge(createdAt: string, t: WebTranslate) {
  const timestamp = Date.parse(createdAt);
  if (!Number.isFinite(timestamp)) return t("inbox.age.unknown");
  const minutes = Math.max(0, Math.floor((Date.now() - timestamp) / 60000));
  if (minutes === 0) return t("inbox.age.justNow");
  if (minutes < 60) return t("inbox.age.minutes", { count: minutes });
  if (minutes < 1440) return t("inbox.age.hours", { count: Math.floor(minutes / 60) });
  return t("inbox.age.days", { count: Math.floor(minutes / 1440) });
}

/** What the item asks, in one line: the approval's detail, the first question, a decision's title. */
function itemSummary(item: DecisionItem, t: WebTranslate): string {
  if (item.kind === "approval") return item.request.detail ?? item.request.reason ?? t("inbox.kind.approval");
  // A bot decision's question carries its context after a blank line; the list shows the first line.
  if (item.kind === "user_input") return item.request.questions[0]?.question.split("\n")[0] ?? t("inbox.kind.question");
  if (item.kind === "decision") return item.decision.title;
  return t("inbox.kind.approval");
}

const KIND_LABEL_KEY: Record<DecisionItem["kind"], WebTranslationKey> = {
  approval: "inbox.kind.approval",
  user_input: "inbox.kind.question",
  decision: "inbox.kind.decision",
  handoff: "inbox.kind.handoff",
};

// The dock carries bot decisions, resend asks, sign-in asks, secret asks, and handoffs as one-question inputs (seam goat2/dock/requests.ts).
const DOCK_QUESTION_LABEL_KEY: Record<string, WebTranslationKey> = {
  [DECISION_QUESTION_ID]: "inbox.kind.decision",
  [RESEND_QUESTION_ID]: "inbox.kind.resend",
  [SIGNIN_QUESTION_ID]: "inbox.kind.signin",
  [SECRET_QUESTION_ID]: "inbox.kind.secret",
  [HANDOFF_QUESTION_ID]: "inbox.kind.handoff",
};

function kindLabel(item: DecisionItem, t: WebTranslate): string {
  if (item.kind === "user_input" && item.request.questions.length === 1) {
    const firstQuestion = item.request.questions[0];
    const key = firstQuestion ? DOCK_QUESTION_LABEL_KEY[firstQuestion.id] : undefined;
    if (key) return t(key);
  }
  return t(KIND_LABEL_KEY[item.kind]);
}

function InboxLoadingSkeleton() {
  const t = useWebT();
  return (
    <div
      role="status"
      aria-label={t("inbox.loadingAria")}
      data-inbox-loading=""
      className="flex flex-col gap-1.5"
    >
      <span className="sr-only">{t("inbox.loadingSr")}</span>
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
  const t = useWebT();
  const source = useAtomValue(inboxSourceAtom);
  const machine = source.cards[item.ref.threadId]?.machine ?? hostInboxMachineForThread(source, item.ref.threadId);
  const shell = useThreadShell(item.ref);
  const parentShell = useThreadShell(item.routing.parentRef ?? null);
  const parentTitle = parentShell?.title || item.routing.parentTitle;
  const title = shell?.title || item.routing.threadTitle || t("inbox.untitledThread");
  const label = kindLabel(item, t);
  const summary = itemSummary(item, t);

  return (
    <li className="list-none">
      <button
        type="button"
        data-inbox-item={item.id}
        onClick={onOpen}
        aria-label={t("inbox.itemAria", { title, kind: label, summary })}
        className="group flex w-full min-w-0 cursor-pointer flex-col gap-1.5 rounded-xl border border-transparent px-3 py-2.5 text-left wrap-anywhere transition-colors hover:border-border/70 hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span className="flex min-w-0 items-baseline justify-between gap-3">
          <span className="truncate text-sm font-medium text-foreground">{title}</span>
          <span className="flex shrink-0 items-center gap-2">
            <time dateTime={item.createdAt} className="text-xs text-muted-foreground tabular-nums">
              {decisionAge(item.createdAt, t)}
            </time>
            <span className="inline-flex items-center gap-0.5 text-xs text-muted-foreground transition-colors group-hover:text-foreground">
              <span>{t("inbox.open")}</span>
              <ChevronRightIcon className="size-3.5" aria-hidden />
            </span>
          </span>
        </span>
        {machine ? <span className="text-xs text-muted-foreground">{t("inbox.onMachine", { machine: machine.name || machine.nodeId })}</span> : null}
        {parentTitle ? (
          <span className="text-xs text-muted-foreground">
            {t("inbox.askedByAgentIn", { parent: parentTitle })}
          </span>
        ) : null}
        <span className="flex min-w-0 items-baseline gap-2 text-sm text-foreground/90">
          <span className="shrink-0 rounded-md border border-border/80 bg-muted/40 px-1.5 py-px text-2xs font-medium text-muted-foreground">
            {label}
          </span>
          <span className="min-w-0 flex-1 truncate">{summary}</span>
        </span>
        {item.routing.routedTo === "parent" ? (
          <span className="text-xs text-muted-foreground">
            {t("inbox.parentHandling", { parent: parentTitle || t("inbox.parentFallback") })}
          </span>
        ) : null}
        {item.routing.escalation ? (
          <span className="text-xs text-muted-foreground">
            {t("inbox.escalatedBy", {
              by: item.routing.escalation.by,
              reason: item.routing.escalation.reason,
            })}
          </span>
        ) : null}
      </button>
    </li>
  );
}

/** A waiting thread listed from its card: title, machine, what it waits on, age, and the same open affordance. */
function InboxCardItem({ row, onOpen }: { readonly row: InboxCardRow; readonly onOpen: () => void }) {
  const t = useWebT();
  const title = row.title || t("inbox.untitledThread");
  const label = t("inbox.kind.needsYou");
  const summary = row.summary || t("inbox.needsYouFallback");
  if (row.outdated) return (
    <li data-inbox-card={row.key} className="list-none px-3 py-2.5">
      <p className="text-sm font-medium text-foreground">{title}</p>
      <p className="text-xs text-muted-foreground">{t("inbox.updateRemote", { machine: row.machineName ?? "" })}</p>
      <p className="text-sm text-foreground/90">{summary}</p>
    </li>
  );
  return (
    <li className="list-none">
      <button
        type="button"
        data-inbox-card={row.key}
        onClick={onOpen}
        aria-label={t("inbox.itemAria", { title, kind: label, summary })}
        className="group flex w-full min-w-0 cursor-pointer flex-col gap-1.5 rounded-xl border border-transparent px-3 py-2.5 text-left wrap-anywhere transition-colors hover:border-border/70 hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span className="flex min-w-0 items-baseline justify-between gap-3">
          <span className="truncate text-sm font-medium text-foreground">{title}</span>
          <span className="flex shrink-0 items-center gap-2">
            <time dateTime={row.at} className="text-xs text-muted-foreground tabular-nums">
              {decisionAge(row.at, t)}
            </time>
            <span className="inline-flex items-center gap-0.5 text-xs text-muted-foreground transition-colors group-hover:text-foreground">
              <span>{t("inbox.open")}</span>
              <ChevronRightIcon className="size-3.5" aria-hidden />
            </span>
          </span>
        </span>
        {row.machineName ? (
          <span className="text-xs text-muted-foreground">{t("inbox.onMachine", { machine: row.machineName })}</span>
        ) : null}
        <span className="flex min-w-0 items-baseline gap-2 text-sm text-foreground/90">
          <span className="shrink-0 rounded-md border border-border/80 bg-muted/40 px-1.5 py-px text-2xs font-medium text-muted-foreground">
            {label}
          </span>
          <span className="min-w-0 flex-1 truncate">{summary}</span>
          {row.asks > 1 ? (
            <span className="shrink-0 text-xs text-muted-foreground tabular-nums">{t("inbox.requestsOther", { count: row.asks })}</span>
          ) : null}
        </span>
      </button>
    </li>
  );
}

export function InboxScreen({ onOpenThread }: { readonly onOpenThread: (threadId: string) => void }) {
  const t = useWebT();
  const snapshot = useAtomValue(decisionInbox.itemsAtom);
  const items = orderDecisionQueue(snapshot.items, []);
  // Waiting threads whose requests are not loaded here (past a watch limit or on an outdated peer): one row each,
  // after the loaded requests, so every waiting thread at 100 machines is listed and opens its thread.
  const cardRows = inboxCardRows(useAtomValue(inboxSourceAtom));
  // Counted per request, as the feed and the rail count them.
  const listed = items.length + cardRows.reduce((sum, row) => sum + row.asks, 0);
  return (
    <div data-goat2-inbox="" className="flex h-full min-h-0 flex-1 flex-col">
      <SidebarInset>
        <div className="flex h-dvh min-h-0 flex-col overflow-hidden">
          <main className="min-h-0 flex-1 overflow-y-auto">
            <WorkspacePageContainer>
              <h1 className="sr-only">{t("inbox.title")}</h1>
              <div className="mb-3 flex items-baseline justify-between gap-3">
                <p className="text-sm text-muted-foreground">
                  {t("inbox.subtitle")}
                </p>
                {listed > 0 ? (
                  <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                    {listed === 1
                      ? t("inbox.countOne", { count: listed })
                      : t("inbox.countOther", { count: listed })}
                  </span>
                ) : null}
              </div>
              {snapshot.isLoading ? <InboxLoadingSkeleton /> : null}
              {listed > 0 ? (
                <ul aria-label={t("inbox.listAria")} className="flex flex-col gap-1">
                  {items.map((item) => (
                    <InboxItem
                      key={item.id}
                      item={item}
                      onOpen={() => onOpenThread(item.ref.threadId)}
                    />
                  ))}
                  {cardRows.map((row) => (
                    <InboxCardItem key={row.key} row={row} onOpen={() => onOpenThread(row.key)} />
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
                    <p className="text-sm font-medium text-foreground">{t("inbox.emptyTitle")}</p>
                    <p className="mt-0.5 text-xs text-muted-foreground">
                      {t("inbox.emptyDescription")}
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
