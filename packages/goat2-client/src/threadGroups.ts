import type { ClientFrame, HostFrame, OrchestrationRequest, ThreadCard, ThreadCardPullRequest, ThreadGroup, ThreadGroupMember } from "@goat2/contracts-rs";

export type ThreadGroupsFrame = Extract<HostFrame, { type: "thread_groups" }>;
export type OrchestrationCommand = Omit<Extract<ClientFrame, { type: "orchestration_change" }>, "reqId" | "clientRequestId">;

/** Ignore a snapshot from an old subscription after reconnecting; merge paginated pages cleanly. */
export function applyThreadGroupsFrame(groups: readonly ThreadGroup[], subId: string, frame: ThreadGroupsFrame): readonly ThreadGroup[] {
  if (frame.subId !== subId) return groups;
  if (!frame.cursor) return frame.groups;
  const seen = new Set(groups.map((g) => g.groupId));
  const merged = [...groups];
  for (const g of frame.groups) {
    if (!seen.has(g.groupId)) {
      seen.add(g.groupId);
      merged.push(g);
    }
  }
  return merged;
}

export function orchestrationChangeCommand(request: OrchestrationRequest): OrchestrationCommand {
  return { type: "orchestration_change", request };
}

export interface ResolvedGroupMember {
  member: ThreadGroupMember;
  card: ThreadCard | undefined;
}

/**
 * Resolve local cards against the group owner; remote cards carry their node ID explicitly. Tokens and cost add up the
 * members' context usage (cost per currency, as each engine reports it).
 */
export function resolveThreadGroup(group: ThreadGroup, cards: readonly ThreadCard[]) {
  const byMachine = new Map<string, Map<string, ThreadCard>>();
  for (const card of cards) {
    const machine = card.machine?.nodeId ?? group.ownerMachine;
    let threads = byMachine.get(machine);
    if (!threads) byMachine.set(machine, threads = new Map());
    threads.set(card.id, card);
  }
  const machines = new Map<string, ResolvedGroupMember[]>();
  const statusCounts: Record<string, number> = {};
  const needsYou: Array<{ member: ThreadGroupMember; reason: string }> = [];
  const pullRequests: ThreadCardPullRequest[] = [];
  const costs: Record<string, number> = {};
  let usedTokens = 0;
  for (const member of group.members) {
    const card = byMachine.get(member.machineId)?.get(member.threadId);
    let members = machines.get(member.machineId);
    if (!members) machines.set(member.machineId, members = []);
    members.push({ member, card });
    if (!card) continue;
    statusCounts[card.status] = (statusCounts[card.status] ?? 0) + 1;
    usedTokens += card.contextUsage?.usedTokens ?? 0;
    const cost = card.contextUsage?.cost;
    if (cost && Number.isFinite(cost.amount)) costs[cost.currency] = (costs[cost.currency] ?? 0) + cost.amount;
    if (card.needsYou) needsYou.push({ member, reason: card.needsYou.summary });
    pullRequests.push(...(card.pullRequests ?? []).filter((pr) => pr.state === "open"));
  }
  return { machines: [...machines].map(([machineId, members]) => ({ machineId, members })), statusCounts, usedTokens, costs, needsYou, pullRequests };
}

import type { HostStatusSource } from "./fleetUsageFeed.ts";

export interface ThreadGroupsFeed {
  supported: boolean | null;
  live: boolean;
  groups: readonly ThreadGroup[];
  refusal: string | null;
}

export class ThreadGroupsFeedController {
  private readonly watchers = new Set<(feed: ThreadGroupsFeed) => void>();
  private feed: ThreadGroupsFeed = { supported: null, live: false, groups: [], refusal: null };
  private open = false;
  private subId: string | null = null;
  private stopStatus: (() => void) | null = null;
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextSubId: (prefix: string) => string;
  private readonly status: HostStatusSource;
  constructor(send: (frame: ClientFrame) => void, nextSubId: (prefix: string) => string, status: HostStatusSource) { this.send = send; this.nextSubId = nextSubId; this.status = status; }

  watch(cb: (feed: ThreadGroupsFeed) => void): () => void {
    this.watchers.add(cb);
    if (this.watchers.size === 1) this.stopStatus = this.status.watch((status, event) => {
      if (status) this.setSupported(status.threadGroups === true);
      else if (event === "error") this.setSupported(false);
      else this.setSupported(null);
    });
    cb(this.feed);
    return () => {
      if (!this.watchers.delete(cb) || this.watchers.size) return;
      this.stopStatus?.();
      this.stopStatus = null;
      this.unsubscribe();
      this.feed = { supported: null, live: false, groups: [], refusal: null };
    };
  }
  onOpen(): void { this.open = true; this.setSupported(this.feed.supported); }
  onClosed(): void { this.open = false; this.subId = null; this.publish({ ...this.feed, supported: null, live: false, refusal: null }); }
  onFrame(frame: HostFrame): boolean {
    if (!this.subId || !("subId" in frame) || frame.subId !== this.subId) return false;
    if (frame.type === "thread_groups") this.publish({ ...this.feed, live: true, groups: applyThreadGroupsFrame(this.feed.groups, this.subId, frame), refusal: null });
    else if (frame.type === "error") { this.subId = null; this.publish({ ...this.feed, live: false, refusal: frame.message || frame.code }); }
    else return false;
    return true;
  }
  private setSupported(supported: boolean | null): void {
    if (supported !== true) this.unsubscribe();
    this.publish({ ...this.feed, supported, live: supported === true && this.feed.live });
    if (supported && this.open && this.watchers.size && !this.subId && !this.feed.refusal) {
      this.subId = this.nextSubId("thread-groups");
      this.send({ type: "subscribe_thread_groups", subId: this.subId });
    }
  }
  private unsubscribe(): void {
    if (this.open && this.subId) this.send({ type: "unsubscribe", subId: this.subId });
    this.subId = null;
  }
  private publish(feed: ThreadGroupsFeed): void { this.feed = feed; for (const cb of [...this.watchers]) cb(feed); }
}
