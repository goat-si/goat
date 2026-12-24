// The Live Orchestration Board's view of a group: members by machine with their cards (remote cards come over the
// existing Pen 2 card subscription), what each member can be asked, and the board's summary line.
import { resolveThreadGroup, threadKey, type ThreadGroupsFeed } from "@goat2/client";
import type { ClientFrame, MachineRef, OrchestrationRequest, ThreadCard, ThreadGroup } from "@goat2/contracts-rs";

/** The HostClient calls the board makes. */
export interface BoardClient {
  readonly watchThreadGroups: (cb: (feed: ThreadGroupsFeed) => void) => () => void;
  /** The client's state (its cards), read while a board is open. */
  readonly subscribe: (cb: () => void) => () => void;
  readonly subscribeCards?: (cb: () => void) => () => void;
  readonly getSnapshot: () => { readonly state: { readonly cards: Readonly<Record<string, ThreadCard>> } };
  /** Loads members' cards the host held back (projectPages.ts); a host without pages sent them all. */
  readonly lookupProjectCards?: (keys: readonly string[]) => Promise<boolean>;
  readonly projectPages?: { readonly partial: boolean };
  readonly changeOrchestration: (request: OrchestrationRequest) => Promise<{ readonly ok: boolean; readonly error?: { readonly message?: string }; readonly value?: { readonly forceStop?: { readonly status: string } } }>;
  readonly command: (body: Extract<ClientFrame, { type: "stop_thread" }> extends infer F ? Omit<F, "reqId" | "clientRequestId"> : never) => Promise<{ readonly ok: boolean; readonly error?: { readonly message?: string } }>;
}

export interface BoardMember {
  readonly key: string;
  readonly threadId: string;
  readonly role: string;
  readonly card: ThreadCard | undefined;
  /** On the machine the client is connected to: force stop reaches it. */
  readonly local: boolean;
  readonly machine: MachineRef | null;
}

export interface BoardMachine {
  readonly machineId: string;
  readonly name: string;
  readonly local: boolean;
  readonly members: readonly BoardMember[];
}

export interface BoardView {
  readonly machines: readonly BoardMachine[];
  readonly running: number;
  readonly needsYou: number;
  readonly idle: number;
  readonly usedTokens: number;
  /** Cost per currency, as each member's engine reports it. */
  readonly costs: Readonly<Record<string, number>>;
  readonly openPullRequests: number;
}

/** The group against the client's cards. A card relayed from another machine carries that machine. */
export function boardView(group: ThreadGroup, cards: Readonly<Record<string, ThreadCard>>): BoardView {
  const all = Object.values(cards);
  const resolved = resolveThreadGroup(group, all);
  const machines = resolved.machines.map(({ machineId, members }) => {
    const local = machineId === group.ownerMachine;
    const named = members.find((m) => m.card?.machine)?.card?.machine ?? null;
    return {
      machineId,
      local,
      name: local ? "" : (named?.name ?? machineId),
      members: members.map(({ member, card }) => {
        const machine = local ? null : (card?.machine ?? { nodeId: machineId, name: named?.name ?? machineId });
        return { key: threadKey(member.threadId, machine), threadId: member.threadId, role: member.role, card, local, machine };
      }),
    };
  });
  const count = (status: string) => resolved.statusCounts[status] ?? 0;
  return {
    machines: machines.sort((a, b) => Number(b.local) - Number(a.local) || a.name.localeCompare(b.name)),
    running: count("running") + count("queued"),
    needsYou: resolved.needsYou.length,
    idle: count("idle"),
    usedTokens: resolved.usedTokens,
    costs: resolved.costs,
    openPullRequests: resolved.pullRequests.length,
  };
}

/** The members whose cards this client does not have. */
export const missingMembers = (group: ThreadGroup, cards: Readonly<Record<string, ThreadCard>>): readonly string[] =>
  boardView(group, cards).machines.flatMap((m) => m.members).flatMap((member) => (member.card ? [] : [member.key]));

/** A cost in its currency (an engine may report one Intl does not know: then the code and the amount). */
export function formatCost(amount: number, currency: string): string {
  try {
    return new Intl.NumberFormat(undefined, { style: "currency", currency, maximumFractionDigits: amount > 0 && amount < 0.01 ? 4 : 2 }).format(amount);
  } catch {
    return currency + " " + amount.toFixed(2);
  }
}

/** Whether a member's card shows something a stop can end. */
export function stoppable(card: ThreadCard | undefined): boolean {
  return card !== undefined && (card.status === "running" || card.status === "queued" || card.activeRunId != null);
}

/** The board's status label key of a card status. */
export function statusKey(status: string | undefined): "running" | "queued" | "needsYou" | "failed" | "idle" | "unknown" {
  switch (status) {
    case "running": case "queued": case "failed": case "idle":
      return status;
    case "needs_you":
      return "needsYou";
    default:
      return "unknown";
  }
}

/** The force stop the board sends for a member on this machine: fenced to the run the board shows. */
export function forceStopRequest(member: BoardMember, reason: string): OrchestrationRequest {
  const runId = member.card?.activeRunId;
  return { op: "force_stop", input: { threadId: member.threadId, reason, ...(runId ? { runId } : {}) } };
}
