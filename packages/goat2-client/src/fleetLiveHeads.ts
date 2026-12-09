// FLEET-WIRE-3: the fleet feed's live heads (#4502, `FleetMachine.liveHeads` / `FleetMachineSummary.liveHeads`) as the
// rows Web's sidebar and Mobile's Home list: every online peer's running and needs-you threads with no card link open.
// A thread whose full card (Web) or shell (Mobile) the client holds is left out, so the richer row wins and no thread
// is listed twice; Web and Mobile share this projection so both list the same rows in the same order.
import type { FleetLiveHead, FleetLiveHeads, FleetMachine, MachineRef } from "@goat2/contracts-rs";
import { threadKey } from "./threadIdentity.ts";
import { fleetMachineOnline } from "./fleetMachineState.ts";
import type { LiveHeadStatus } from "./liveHeads.ts";

function isCount(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isOptionalString(value: unknown): boolean {
  return value === undefined || typeof value === "string";
}

function isLiveHead(value: unknown): value is FleetLiveHead {
  if (typeof value !== "object" || value === null) return false;
  const head = value as Record<string, unknown>;
  return (
    typeof head.threadId === "string" &&
    head.threadId.length > 0 &&
    typeof head.titleShort === "string" &&
    (head.status === "running" || head.status === "needs_you") &&
    typeof head.providerInstanceId === "string" &&
    isCount(head.activityBucket30s) &&
    isOptionalString(head.parentThreadId) &&
    isOptionalString(head.launchedByNodeId) &&
    isOptionalString(head.needsYouKind) &&
    isOptionalString(head.requestHash) &&
    (head.unreadAttention === undefined || typeof head.unreadAttention === "boolean")
  );
}

/**
 * A machine's or summary's live heads when well formed, whole or not at all (one digest at one version); absent for a
 * host before #4502 or a digest the hub has not pulled yet.
 */
export function fleetLiveHeadsOf(source: { readonly liveHeads?: unknown }): FleetLiveHeads | undefined {
  const value = source.liveHeads;
  if (typeof value !== "object" || value === null) return undefined;
  const digest = value as Record<string, unknown>;
  if (
    !isCount(digest.storeEpoch) ||
    !isCount(digest.digestSeq) ||
    !isCount(digest.overflow) ||
    typeof digest.contentHash !== "string" ||
    !Array.isArray(digest.heads) ||
    !digest.heads.every(isLiveHead)
  ) {
    return undefined;
  }
  return value as FleetLiveHeads;
}

/** One live thread of another machine, as a list row. */
export interface FleetLiveHeadRow {
  /** Web's machine-scoped thread key (`threadKey(threadId, machine)`): the key a full card of this thread has. */
  readonly key: string;
  readonly nodeId: string;
  readonly machine: MachineRef;
  readonly threadId: string;
  /** The host's short title (at most 48 characters). */
  readonly title: string;
  /** `needs_you` when the thread or a subagent folded under it waits on the person. */
  readonly status: LiveHeadStatus;
  readonly providerInstanceId: string;
  /** The latest 30 s activity bucket of the thread and the subagents folded under it. */
  readonly activityBucket30s: number;
  readonly needsYouKind?: string | undefined;
  readonly unreadAttention: boolean;
  /** Live subagent threads folded under this row (their parent is live on the same machine). */
  readonly foldedChildren: number;
}

export interface FleetLiveHeadRowsOptions {
  /** This machine's node id; null when the feed does not say which machine it is (nothing is listed then). */
  readonly localNodeId: string | null;
  /** True when the client holds the thread's full card (Web) or shell (Mobile): that row wins over the head. */
  readonly hydrated: (nodeId: string, threadId: string) => boolean;
  /** Machines whose heads are left out (Mobile: machines the phone is paired with directly). */
  readonly skipNode?: ((nodeId: string) => boolean) | undefined;
}

const STATUS_RANK: Readonly<Record<LiveHeadStatus, number>> = { needs_you: 0, running: 1 };

function compareText(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/** The head a subagent head folds under: its nearest live ancestor on the same machine (itself when none). */
function rootOf(head: FleetLiveHead, byId: ReadonlyMap<string, FleetLiveHead>): FleetLiveHead {
  let root = head;
  const seen = new Set<string>([head.threadId]);
  for (let parent = byId.get(head.parentThreadId ?? ""); parent !== undefined; parent = byId.get(parent.parentThreadId ?? "")) {
    if (seen.has(parent.threadId)) return head; // a parent cycle: list each head as its own row
    seen.add(parent.threadId);
    root = parent;
  }
  return root;
}

/**
 * Every online (not switched off here), uncached peer's live heads not already shown by a full card, one row per thread
 * tree: a subagent whose
 * parent is live on the same machine and not loaded folds into the parent's row (a request of the child lifts the row to
 * needs-you); loaded heads are left out before folding.
 * Ordered needs-you first, newest bucket first, then nodeId and threadId (code-unit order): the same input always yields
 * the same list. This machine's own heads are never listed (its threads are its own cards), and nothing is listed when
 * the feed does not say which machine this is.
 */
export function fleetLiveHeadRows(
  machines: ReadonlyArray<FleetMachine>,
  options: FleetLiveHeadRowsOptions,
): ReadonlyArray<FleetLiveHeadRow> {
  if (options.localNodeId === null) return [];
  const rows: FleetLiveHeadRow[] = [];
  for (const machine of machines) {
    const ref = machine.status.machine;
    const nodeId = ref.nodeId;
    if (nodeId === options.localNodeId || !fleetMachineOnline(machine.status) || machine.cached === true) continue;
    if (options.skipNode?.(nodeId) === true) continue;
    // A head whose card or shell is loaded is shown by that row: it is dropped before folding, so a loaded child never
    // lists again under its parent's head, and a child under a loaded parent keeps its own row (and its request).
    const heads = fleetLiveHeadsOf(machine)?.heads.filter((head) => !options.hydrated(nodeId, head.threadId));
    if (heads === undefined || heads.length === 0) continue;
    const byId = new Map(heads.map((head) => [head.threadId, head]));
    const folded = new Map<string, FleetLiveHead[]>();
    for (const head of heads) {
      const root = rootOf(head, byId);
      const group = folded.get(root.threadId);
      if (group === undefined) folded.set(root.threadId, root === head ? [head] : [root, head]);
      else if (root !== head) group.push(head);
      else if (group[0] !== head) group.unshift(head);
    }
    for (const [rootId, group] of folded) {
      const root = group[0];
      if (root === undefined) continue;
      const waiting = group.find((head) => head.status === "needs_you");
      rows.push({
        key: threadKey(rootId, ref),
        nodeId,
        machine: { nodeId, name: ref.name },
        threadId: rootId,
        title: root.titleShort,
        status: waiting === undefined ? "running" : "needs_you",
        providerInstanceId: root.providerInstanceId,
        activityBucket30s: Math.max(...group.map((head) => head.activityBucket30s)),
        ...(waiting?.needsYouKind !== undefined ? { needsYouKind: waiting.needsYouKind } : {}),
        unreadAttention: group.some((head) => head.unreadAttention === true),
        foldedChildren: group.length - 1,
      });
    }
  }
  return rows.sort(compareFleetLiveHeadRows);
}

/** The live rows' order: needs-you first, newest bucket first, then nodeId and threadId (code-unit order). */
export function compareFleetLiveHeadRows(a: FleetLiveHeadRow, b: FleetLiveHeadRow): number {
  return (
    STATUS_RANK[a.status] - STATUS_RANK[b.status] ||
    b.activityBucket30s - a.activityBucket30s ||
    compareText(a.nodeId, b.nodeId) ||
    compareText(a.threadId, b.threadId)
  );
}

function sameRow(a: FleetLiveHeadRow, b: FleetLiveHeadRow): boolean {
  return (
    a.key === b.key &&
    a.machine.name === b.machine.name &&
    a.title === b.title &&
    a.status === b.status &&
    a.providerInstanceId === b.providerInstanceId &&
    a.activityBucket30s === b.activityBucket30s &&
    a.needsYouKind === b.needsYouKind &&
    a.unreadAttention === b.unreadAttention &&
    a.foldedChildren === b.foldedChildren
  );
}

/** `previous` when `next` lists the same rows with the same fields (no re-render on a reading-only update), else `next`. */
export function keepFleetLiveHeadRows(
  previous: ReadonlyArray<FleetLiveHeadRow>,
  next: ReadonlyArray<FleetLiveHeadRow>,
): ReadonlyArray<FleetLiveHeadRow> {
  if (previous.length !== next.length) return next;
  for (let i = 0; i < next.length; i++) {
    const before = previous[i];
    const after = next[i];
    if (before === undefined || after === undefined || !sameRow(before, after)) return next;
  }
  return previous;
}
