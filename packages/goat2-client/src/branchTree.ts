// Pure deterministic branch-tree projection for in-thread conversation rewind & turn branching (< 1/2 >).
// Mirrors crates/goat2-host-ports/src/core/branch.rs with an O(N) scan and an O(1) zero-allocation
// fast path for linear threads.
import type { LogLine } from "@goat2/contracts-rs";

/** Sibling switcher metadata attached to a user turn whose branch point has > 1 sibling runs. */
export interface BranchSiblingInfo {
  readonly runId: string;
  /** 1-based position of `runId` among siblings at its branch point. */
  readonly index: number;
  /** Total sibling runs at this branch point (>= 2). */
  readonly total: number;
  /** Ordered sibling run IDs in chronological creation order. */
  readonly siblings: readonly string[];
  readonly prevRunId: string | null;
  readonly nextRunId: string | null;
}

/** Projected branch topology and active-branch visibility mask for a thread's log lines. */
export interface ThreadBranchProjection {
  readonly hasBranches: boolean;
  readonly activeHeadRunId: string | null;
  readonly activeRunIds: ReadonlySet<string>;
  readonly siblingsByRunId: ReadonlyMap<string, BranchSiblingInfo>;
  /**
   * Non-null when the thread is currently rewound to an ancestor (or root) that already has child
   * runs, so the UI can show a "Rewound — send to start a new branch or return to previous branch"
   * strip pointing at the most recently active leaf below `activeHeadRunId`.
   */
  readonly rejoinRunId: string | null;
  readonly rewoundBeforeRunId: string | null;
  /**
   * When `null`, the thread is linear and all lines are visible (fast path).
   * When non-null, contains the exact `line.seq` values belonging to the active branch.
   */
  readonly visibleLineSeqs: ReadonlySet<number> | null;
}

const EMPTY_RUN_SET: ReadonlySet<string> = new Set<string>();
const EMPTY_SIBLINGS_MAP: ReadonlyMap<string, BranchSiblingInfo> = new Map<string, BranchSiblingInfo>();

/** Shared zero-allocation projection returned for every linear thread. */
export const EMPTY_BRANCH_PROJECTION: ThreadBranchProjection = {
  hasBranches: false,
  activeHeadRunId: null,
  activeRunIds: EMPTY_RUN_SET,
  siblingsByRunId: EMPTY_SIBLINGS_MAP,
  rejoinRunId: null,
  rewoundBeforeRunId: null,
  visibleLineSeqs: null,
};

interface RunNode {
  readonly runId: string;
  readonly parentRunId: string | null;
  lastActiveSeq: number;
  readonly creationOrder: number;
}

const ROOT_KEY = "__root__";

function parentKey(parentRunId: string | null): string {
  return parentRunId === null ? ROOT_KEY : `run:${parentRunId}`;
}

function lineRunId(line: LogLine): string | null {
  switch (line.type) {
    case "input.delivered":
    case "input.steering":
    case "input.steer_read":
    case "run.started":
    case "run.accepted":
    case "item.completed":
    case "run.finished":
      return line.runId;
    case "request.opened":
    case "user.notified":
      return line.runId ?? null;
    default:
      return null;
  }
}

function hasAnyBranchEvidence(lines: ReadonlyArray<LogLine>): boolean {
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (!line) continue;
    if (line.type === "branch.switched") return true;
    if (line.type === "checkpoint" && line.fold.branchState !== undefined) return true;
  }
  return false;
}

function resolveMruLeaf(
  startRunId: string,
  nodes: ReadonlyMap<string, RunNode>,
  children: ReadonlyMap<string, readonly string[]>,
): string {
  let cur = startRunId;
  const seen = new Set<string>();
  while (!seen.has(cur)) {
    seen.add(cur);
    const kids = children.get(parentKey(cur));
    if (!kids || kids.length === 0) break;
    let best: RunNode | undefined;
    for (const cid of kids) {
      const node = nodes.get(cid);
      if (!node) continue;
      if (
        !best ||
        node.lastActiveSeq > best.lastActiveSeq ||
        (node.lastActiveSeq === best.lastActiveSeq && node.creationOrder > best.creationOrder)
      ) {
        best = node;
      }
    }
    if (!best) break;
    cur = best.runId;
  }
  return cur;
}

/**
 * Project the branch tree and active-branch line visibility mask from a thread's `LogLine[]`.
 * Linear threads return the shared `EMPTY_BRANCH_PROJECTION` singleton with zero allocations.
 */
export function projectThreadBranches(lines: ReadonlyArray<LogLine>): ThreadBranchProjection {
  if (!hasAnyBranchEvidence(lines)) {
    return EMPTY_BRANCH_PROJECTION;
  }

  const nodes = new Map<string, RunNode>();
  const children = new Map<string, string[]>();
  const ownerHeadBySeq = new Map<number, string | null>();
  const inputRunById = new Map<string, string>();
  let activeHead: string | null = null;
  let rewoundBeforeRunId: string | null = null;
  let nextOrder = 0;

  for (const line of lines) {
    ownerHeadBySeq.set(line.seq, activeHead);
    switch (line.type) {
      case "checkpoint": {
        if (activeHead === null && line.fold.branchState !== undefined) {
          activeHead = line.fold.branchState.activeHeadRunId;
        }
        break;
      }
      case "branch.switched": {
        activeHead = line.activeHeadRunId;
        rewoundBeforeRunId = line.rewoundBeforeRunId ?? null;
        if (activeHead !== null) {
          const headNode = nodes.get(activeHead);
          if (headNode && line.seq > headNode.lastActiveSeq) headNode.lastActiveSeq = line.seq;
        }
        break;
      }
      case "run.started": {
        const parent = activeHead;
        for (const inputId of line.inputIds) {
          inputRunById.set(inputId, line.runId);
        }
        const existing = nodes.get(line.runId);
        if (existing) {
          if (line.seq > existing.lastActiveSeq) existing.lastActiveSeq = line.seq;
        } else {
          const node: RunNode = {
            runId: line.runId,
            parentRunId: parent,
            lastActiveSeq: line.seq,
            creationOrder: nextOrder++,
          };
          nodes.set(line.runId, node);
          const key = parentKey(parent);
          const list = children.get(key);
          if (list) list.push(line.runId);
          else children.set(key, [line.runId]);
        }
        activeHead = line.runId;
        rewoundBeforeRunId = null;
        break;
      }
      case "input.delivered": {
        if (line.outcome === "accepted") {
          inputRunById.set(line.inputId, line.runId);
        }
        break;
      }
      case "run.finished": {
        const finishedNode = nodes.get(line.runId);
        if (finishedNode && line.seq > finishedNode.lastActiveSeq) finishedNode.lastActiveSeq = line.seq;
        break;
      }
      default:
        break;
    }
  }

  // Single O(N) bottom-up pass (reverse creation order): propagate child MRU activity to parents.
  const byReverseOrder = [...nodes.values()].sort((a, b) => b.creationOrder - a.creationOrder);
  for (const node of byReverseOrder) {
    if (node.parentRunId === null) continue;
    const parent = nodes.get(node.parentRunId);
    if (parent && node.lastActiveSeq > parent.lastActiveSeq) {
      parent.lastActiveSeq = node.lastActiveSeq;
    }
  }

  const activeRunIds = new Set<string>();
  let cur: string | null = activeHead;
  while (cur !== null && !activeRunIds.has(cur)) {
    activeRunIds.add(cur);
    cur = nodes.get(cur)?.parentRunId ?? null;
  }

  const siblingsByRunId = new Map<string, BranchSiblingInfo>();
  for (const runId of activeRunIds) {
    const node = nodes.get(runId);
    if (!node) continue;
    const sibs = children.get(parentKey(node.parentRunId));
    if (!sibs || sibs.length <= 1) continue;
    const pos = sibs.indexOf(runId);
    if (pos < 0) continue;
    siblingsByRunId.set(runId, {
      runId,
      index: pos + 1,
      total: sibs.length,
      siblings: sibs,
      prevRunId: pos > 0 ? (sibs[pos - 1] ?? null) : null,
      nextRunId: pos + 1 < sibs.length ? (sibs[pos + 1] ?? null) : null,
    });
  }

  // If `activeHead` already has child runs, the user rewound without sending a new branch turn yet.
  let rejoinRunId: string | null = null;
  const directChildren = children.get(parentKey(activeHead));
  if (directChildren && directChildren.length > 0) {
    let best: RunNode | undefined;
    for (const cid of directChildren) {
      const node = nodes.get(cid);
      if (!node) continue;
      if (
        !best ||
        node.lastActiveSeq > best.lastActiveSeq ||
        (node.lastActiveSeq === best.lastActiveSeq && node.creationOrder > best.creationOrder)
      ) {
        best = node;
      }
    }
    if (best) {
      rejoinRunId = resolveMruLeaf(best.runId, nodes, children);
    }
  }

  const visibleLineSeqs = new Set<number>();
  for (const line of lines) {
    if (line.type === "thread.created" || line.type === "checkpoint" || line.type === "thread.changed") {
      visibleLineSeqs.add(line.seq);
      continue;
    }
    if (line.type === "branch.switched") {
      continue;
    }
    if (line.type === "input.accepted" || line.type === "input.changed") {
      // Keep inputs accepted on the active branch (including queued inputs owned by `activeHead`).
      const assignedRun = inputRunById.get(line.inputId);
      if (assignedRun !== undefined) {
        if (activeRunIds.has(assignedRun)) visibleLineSeqs.add(line.seq);
      } else {
        const owner = ownerHeadBySeq.get(line.seq) ?? null;
        if (owner === null || activeRunIds.has(owner)) visibleLineSeqs.add(line.seq);
      }
      continue;
    }
    const rid = lineRunId(line);
    if (rid !== null) {
      if (activeRunIds.has(rid)) visibleLineSeqs.add(line.seq);
      continue;
    }
    const owner = ownerHeadBySeq.get(line.seq) ?? null;
    if (owner === null || activeRunIds.has(owner)) {
      visibleLineSeqs.add(line.seq);
    }
  }

  return {
    hasBranches: true,
    activeHeadRunId: activeHead,
    activeRunIds,
    siblingsByRunId,
    rejoinRunId,
    rewoundBeforeRunId,
    visibleLineSeqs,
  };
}
