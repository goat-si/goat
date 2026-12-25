// The Live Orchestration Board (P15-6): one thread group across machines, live from the cards the client already holds
// (a remote member's card comes over the existing Pen 2 card subscription; the board subscribes to nothing). Per machine:
// each member's status, tokens, the reason it needs you and its open pull requests, with Open and Force stop (this
// machine: thread.force_stop's hard teardown) or Stop (another machine: the ordinary stop, relayed to it).
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { SummaryPreview } from "../CardPreview.tsx";
import { useState, useSyncExternalStore } from "react";
import type { ThreadCard, ThreadGroup } from "@goat2/contracts-rs";
import { Dialog, DialogDescription, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "../components/ui/dialog.tsx";
import { CircleStopIcon, ExternalLinkIcon, GitPullRequestArrowIcon, LaptopIcon, ServerIcon, TriangleAlertIcon } from "../components/solar/index.tsx";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { toastManager } from "../components/ui/toast.tsx";
import "../i18n/groups/orchestration.ts";
import { useWebT } from "../i18n/index.ts";
import { boardView, closeOrchestrationBoard, forceStopRequest, formatCost, missingMembers, statusKey, stoppable, useThreadGroups, type BoardClient, type BoardMember } from "../features/orchestration/index.ts";
import { sectionTitle } from "./sectionMenu.ts";
import { ContinueOnMachineDialog, type HandoffPeerMachine } from "./ContinueOnMachineDialog.tsx";

export interface OpenOrchestrationBoardProps {
  readonly groupId: string;
  readonly client: BoardClient;
  readonly onOpenThread: (key: string) => void;
  readonly onError: (message: string) => void;
}

export function OpenOrchestrationBoard({ groupId, client, onOpenThread, onError }: OpenOrchestrationBoardProps) {
  const feed = useThreadGroups(client);
  const group = feed.groups.find((g) => g.groupId === groupId) ?? null;
  // Tokens, cost and pull requests add up every member, finished ones the host held back included.
  const subscribe = (changed: () => void) => {
    let asked = "";
    const restore = () => {
      const missing = group && client.projectPages?.partial ? missingMembers(group, client.getSnapshot().state.cards) : [];
      if (missing.join("\n") === asked) return;
      asked = missing.join("\n");
      if (missing.length > 0) void client.lookupProjectCards?.(missing);
    };
    restore();
    return cardsSubscribeOf(client)(() => { restore(); changed(); });
  };
  const readCards = () => client.getSnapshot().state.cards;
  const cards = useSyncExternalStore(subscribe, readCards, readCards);
  const peerMachines = group
    ? boardView(group, cards)
        .machines.filter((m) => !m.local)
        .map((m) => ({ nodeId: m.machineId, name: m.name, online: true }))
    : [];
  const handleContinueOnMachine = async (targetNodeId: string) => {
    const answer = await client.changeOrchestration({
      op: "update_group",
      input: {
        groupId,
        expectedRevision: group?.revision ?? 0,
        ...(group?.title ? { title: group.title } : {}),
      },
    });
    if (!answer.ok) {
      throw new Error(answer.error?.message ?? `Failed to hand off to ${targetNodeId}`);
    }
  };
  return (
    <OrchestrationBoard
      group={group}
      cards={cards}
      client={client}
      peerMachines={peerMachines}
      onContinueOnMachine={peerMachines.length > 0 ? handleContinueOnMachine : undefined}
      onClose={closeOrchestrationBoard}
      onOpenThread={(key) => {
        closeOrchestrationBoard();
        onOpenThread(key);
      }}
      onError={onError}
    />
  );
}

export interface OrchestrationBoardProps {
  readonly group: ThreadGroup | null;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly client: BoardClient;
  readonly onClose: () => void;
  readonly onOpenThread: (key: string) => void;
  readonly onError: (message: string) => void;
  readonly peerMachines?: readonly HandoffPeerMachine[] | undefined;
  readonly onContinueOnMachine?: ((targetNodeId: string) => Promise<void>) | undefined;
}

const numberFormat = new Intl.NumberFormat();

export function OrchestrationBoard({
  group,
  cards,
  client,
  onClose,
  onOpenThread,
  onError,
  peerMachines,
  onContinueOnMachine,
}: OrchestrationBoardProps) {
  const webT = useWebT();
  const [stopping, setStopping] = useState<ReadonlySet<string>>(() => new Set());
  const [handoffOpen, setHandoffOpen] = useState(false);
  const view = group ? boardView(group, cards) : null;
  const costs = view ? Object.entries(view.costs).map(([currency, amount]) => formatCost(amount, currency)) : [];

  const stop = async (member: BoardMember) => {
    const title = member.card?.title ?? member.threadId;
    const ok = await confirmWithDialogFallback(
      member.local ? webT("orchestration.board.forceStopConfirm", { title }) : webT("orchestration.board.stopConfirm", { title }),
      { variant: "destructive" },
    );
    if (!ok) return;
    setStopping((current) => new Set(current).add(member.key));
    const answer: { readonly ok: boolean; readonly error?: { readonly message?: string }; readonly value?: { readonly forceStop?: { readonly status: string } } } = member.local
      ? await client.changeOrchestration(forceStopRequest(member, webT("orchestration.board.forceStopReason")))
      : await client.command({ type: "stop_thread", threadId: member.threadId, ...(member.machine ? { machine: member.machine } : {}) });
    setStopping((current) => {
      const next = new Set(current);
      next.delete(member.key);
      return next;
    });
    if (!answer.ok) onError(answer.error?.message ?? webT("orchestration.error.stopFailed"));
    // The thread has not taken the stop yet (an engine that does not answer): it runs when it does.
    else if (answer.value?.forceStop?.status === "pending") toastManager.add({ type: "info", title: webT("orchestration.board.stopPending", { title }) });
  };

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogPopup data-orchestration-board={group?.groupId ?? ""} className="max-w-4xl">
        {handoffOpen && peerMachines && onContinueOnMachine ? (
          <ContinueOnMachineDialog
            machines={peerMachines}
            onTransfer={onContinueOnMachine}
            onClose={() => setHandoffOpen(false)}
          />
        ) : null}
        <DialogHeader>
          <div className="flex items-center justify-between gap-2">
            <DialogTitle>{group ? sectionTitle(group) : webT("orchestration.board.title")}</DialogTitle>
            {peerMachines && onContinueOnMachine ? (
              <button
                type="button"
                data-board-continue-on-machine=""
                onClick={() => setHandoffOpen(true)}
                className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-sm border border-border px-2 text-xs text-foreground hover:bg-accent"
              >
                {webT("worktree.continueOnMachine.title")}
              </button>
            ) : null}
          </div>
          <DialogDescription>
            {view ? (
              <span data-board-summary="" className="tabular-nums">
                {webT("orchestration.board.summary", {
                  running: view.running,
                  needsYou: view.needsYou,
                  idle: view.idle,
                  tokens: numberFormat.format(view.usedTokens),
                  pullRequests: view.openPullRequests,
                })}
                {costs.length > 0 ? " · " + webT("orchestration.board.cost", { cost: costs.join(" + ") }) : null}
              </span>
            ) : (
              webT("orchestration.board.gone")
            )}
          </DialogDescription>
        </DialogHeader>
        <DialogPanel>
          {view && view.machines.length === 0 ? (
            <p className="text-sm text-muted-foreground">{webT("orchestration.board.empty")}</p>
          ) : null}
          {view ? (
            <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
              {view.machines.map((machine) => (
                <section key={machine.machineId} data-board-machine={machine.machineId} className="flex min-w-0 flex-col gap-2 rounded-lg border border-border bg-card p-3">
                  <h3 className="flex min-w-0 items-center gap-1.5 text-xs font-medium text-muted-foreground">
                    {machine.local ? <LaptopIcon aria-hidden="true" className="size-3.5 shrink-0" /> : <ServerIcon aria-hidden="true" className="size-3.5 shrink-0" />}
                    <span className="min-w-0 truncate">{machine.local ? webT("orchestration.board.thisMachine") : machine.name}</span>
                    <span className="ml-auto shrink-0 tabular-nums">{machine.members.length}</span>
                  </h3>
                  <ul className="flex flex-col gap-2">
                    {machine.members.map((member) => (
                      <BoardMemberRow
                        key={member.key}
                        member={member}
                        stopping={stopping.has(member.key)}
                        onFocus={() => onOpenThread(member.key)}
                        onStop={() => void stop(member)}
                      />
                    ))}
                  </ul>
                </section>
              ))}
            </div>
          ) : null}
        </DialogPanel>
      </DialogPopup>
    </Dialog>
  );
}

function BoardMemberRow({ member, stopping, onFocus, onStop }: { readonly member: BoardMember; readonly stopping: boolean; readonly onFocus: () => void; readonly onStop: () => void }) {
  const webT = useWebT();
  const card = member.card;
  const title = card?.title ?? member.threadId;
  const status = statusKey(card?.status);
  const prs = (card?.pullRequests ?? []).filter((pr) => pr.state === "open");
  const role = member.role === "parent" || member.role === "child" ? member.role : "member";
  return (
    <li data-board-member={member.key} data-board-member-status={card?.status ?? "unknown"} className="flex min-w-0 flex-col gap-1 rounded-md bg-background p-2">
      <div className="flex min-w-0 items-center gap-1.5">
        <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">{card?.title ?? member.threadId}</span>
        <span className="shrink-0 text-xs text-muted-foreground">{webT(`orchestration.role.${role}`)}</span>
      </div>
      <div className="flex min-w-0 items-center gap-2 text-xs text-muted-foreground">
        <span data-board-status={status} className={status === "needsYou" ? "text-info-foreground" : undefined}>
          {webT(`orchestration.status.${status}`)}
        </span>
        {card?.contextUsage ? (
          <span className="tabular-nums">{webT("orchestration.board.tokens", { tokens: numberFormat.format(card.contextUsage.usedTokens) })}</span>
        ) : null}
        {card?.contextUsage?.cost ? <span className="tabular-nums">{formatCost(card.contextUsage.cost.amount, card.contextUsage.cost.currency)}</span> : null}
      </div>
      {card?.needsYou ? (
        <p data-board-needs-you="" className="flex min-w-0 items-start gap-1 text-xs text-foreground">
          <TriangleAlertIcon aria-hidden="true" className="mt-0.5 size-3 shrink-0 text-info-foreground" />
          <span className="min-w-0 break-words"><SummaryPreview text={card.needsYou.summary} /></span>
        </p>
      ) : null}
      {prs.length > 0 ? (
        <ul className="flex flex-col gap-0.5">
          {prs.map((pr) => (
            <li key={pr.url} className="min-w-0">
              <a href={pr.url} target="_blank" rel="noreferrer" data-board-pr={pr.url} className="flex min-w-0 items-center gap-1 text-xs text-foreground underline-offset-2 hover:underline">
                <GitPullRequestArrowIcon aria-hidden="true" className="size-3 shrink-0" />
                <span className="min-w-0 truncate">{"#" + pr.number + " " + pr.title}</span>
              </a>
            </li>
          ))}
        </ul>
      ) : null}
      <div className="flex items-center gap-1 pt-1">
        <button type="button" data-board-focus={member.key} onClick={onFocus} disabled={!card} aria-label={webT("orchestration.board.focusFor", { title })}
          className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-sm px-1.5 text-xs text-muted-foreground hover:bg-accent hover:text-foreground disabled:cursor-default disabled:opacity-50">
          <ExternalLinkIcon aria-hidden="true" className="size-3" />
          {webT("orchestration.board.focus")}
        </button>
        {stoppable(card) ? (
          <button type="button" data-board-stop={member.key} data-board-stop-kind={member.local ? "force" : "stop"} onClick={onStop} disabled={stopping}
            aria-label={member.local ? webT("orchestration.board.forceStopFor", { title }) : webT("orchestration.board.stopFor", { title })}
            className="ml-auto inline-flex h-6 cursor-pointer items-center gap-1 rounded-sm px-1.5 text-xs text-destructive hover:bg-destructive/10 disabled:cursor-default disabled:opacity-50">
            <CircleStopIcon aria-hidden="true" className="size-3" />
            {member.local ? webT("orchestration.board.forceStop") : webT("orchestration.board.stop")}
          </button>
        ) : null}
      </div>
    </li>
  );
}
