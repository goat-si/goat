import type { ThreadCard } from "@goat2/contracts-rs";
import { matchesThreadParent, resolveLauncherOwnerKey, threadKey } from "../host/threadIdentity.ts";
import { childLifecycle, isDelegatedChild } from "./childState.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import { agentLineageStatus, cardLineageStatus } from "./lineageStatus.ts";
import { nativeRunKey, type AgentEntry } from "./model.ts";

export interface WorkerNode {
  key: string;
  card?: ThreadCard;
  agent?: AgentEntry;
  children: WorkerNode[];
}

export const isSubagent = (card?: ThreadCard) => !card || !!card.parent || card.launchedBy?.via === "delegate_task";

export function cardAgent(child: ThreadCard, parentThreadId: string): AgentEntry {
  const viewThreadId = threadKey(child.id, child.machine);
  const updatedMs = Date.parse(child.updatedAt);
  const remotePeerLabel = child.machine?.name.trim() || child.machine?.nodeId;
  return {
    key: `thread:${viewThreadId}`, origin: "app_owned", parentThreadId,
    childThreadId: child.id, viewThreadId, itemId: null, runId: child.activeRunId ?? null,
    driver: child.engine.providerInstanceId || null, subagentId: null, title: child.title, task: null,
    providerInstanceId: child.engine.providerInstanceId, model: child.engine.modelSelection.model, effort: null,
    lifecycle: childLifecycle(child),
    needsYou: child.archivedAt === null && cardNeedsYouCount(child) > 0,
    createdAt: child.activeRunStartedAt ? Date.parse(child.activeRunStartedAt) : null,
    updatedAt: Number.isFinite(updatedMs) ? updatedMs : null,
    summary: child.latestAnswerExcerpt || null,
    canOpen: true, canStop: false, canOpenDetail: isSubagent(child),
    ...(remotePeerLabel ? { remotePeerLabel } : {}),
  };
}

function buildThreadTree(
  root: ThreadCard,
  cards: Readonly<Record<string, ThreadCard>>,
  localNodeId: string | null,
) {
  const rootKey = threadKey(root.id, root.machine);
  const tree: WorkerNode = { key: rootKey, card: root, children: [] };
  const children = new Map<string, WorkerNode[]>();
  for (const card of Object.values(cards)) {
    if (!card.parent && !card.launchedBy) continue;
    const key = threadKey(card.id, card.machine);
    if (key === rootKey) continue;
    const launcher = card.launchedBy;
    const parent = card.parent ? threadKey(card.parent.threadId, card.machine)
      : launcher ? resolveLauncherOwnerKey(card, launcher, cards, localNodeId) : null;
    if (!parent) continue;
    const launched = !isSubagent(card);
    if (!card.parent && !launched) {
      if (!isDelegatedChild(card, parent, cards, localNodeId)) continue;
    } else if (!matchesThreadParent(card, parent, cards, {
      localNodeId, matchMode: launched ? "launched_non_delegated" : "direct_or_delegated",
    })) continue;
    const group = children.get(parent) ?? [];
    group.push({ key, card, children: [] });
    children.set(parent, group);
  }

  // Only follow reachable edges. A malformed cycle back to the root was cut above.
  const reachable = new Map([[rootKey, tree]]);
  for (const node of reachable.values()) {
    node.children = children.get(node.key) ?? [];
    for (const child of node.children) reachable.set(child.key, child);
  }
  return { tree, reachable };
}

export function workerTree(
  root: ThreadCard,
  cards: Readonly<Record<string, ThreadCard>>,
  entries: readonly AgentEntry[],
  localNodeId: string | null,
): WorkerNode {
  const { tree, reachable } = buildThreadTree(root, cards, localNodeId);
  if (!entries.length) return tree;
  const native = new Map<string, WorkerNode>();
  const byItem = new Map<string, WorkerNode | null>();
  const byTask = new Map<string, WorkerNode | null>();
  const scope = (agent: AgentEntry, id: string) => nativeRunKey(agent.driver, agent.runId, id);
  const index = (map: Map<string, WorkerNode | null>, key: string, node: WorkerNode) => {
    const previous = map.get(key);
    map.set(key, previous === undefined || previous === node ? node : null);
  };
  for (const agent of entries) {
    if (agent.parentThreadId !== tree.key) continue;
    if (agent.origin === "app_owned") {
      const node = reachable.get(agent.viewThreadId ?? agent.childThreadId ?? "");
      if (node && node !== tree) node.agent = agent;
      continue;
    }
    const child = agent.childThreadId && threadKey(agent.childThreadId, root.machine);
    const linked = child ? reachable.get(child) : undefined;
    const node = linked ?? { key: agent.key, agent, children: [] };
    native.set(agent.key, node);
    if (agent.itemId) index(byItem, scope(agent, agent.itemId), node);
    for (const id of agent.itemAliases ?? []) index(byItem, scope(agent, id), node);
    if (agent.subagentId) index(byTask, scope(agent, agent.subagentId), node);
  }
  const parents = new Map<WorkerNode, WorkerNode>(), missing = new Map<string, WorkerNode>();
  for (const node of native.values()) {
    const agent = node.agent;
    if (node.card || !agent) continue;
    const workflow = agent.workflowKey ? native.get(agent.workflowKey) : undefined;
    const parent = (workflow?.agent?.driver === agent.driver && workflow.agent.runId === agent.runId && workflow)
      || (agent.parentTaskId && byTask.get(scope(agent, agent.parentTaskId)))
      || (agent.parentItemId && byItem.get(scope(agent, agent.parentItemId)));
    if (parent) {
      let ancestor: WorkerNode | undefined = parent;
      while (ancestor && ancestor !== node) ancestor = parents.get(ancestor);
      if (!ancestor) parents.set(node, parent);
    } else if (agent.parentTaskId) {
      // Another agent started it and its record is gone. Group under a stand-in, never the thread itself.
      const key = "missing:" + scope(agent, agent.parentTaskId);
      const stand = missing.get(key) ?? { key, children: [] };
      if (!missing.has(key)) tree.children.push(stand);
      missing.set(key, stand);
      parents.set(node, stand);
    }
    (parents.get(node) ?? tree).children.push(node);
  }
  return tree;
}

export interface Row {
  node: WorkerNode; status: string; children: Row[];
  /** Kept only to connect the workers below it. */
  context?: true;
  /** A past worker on screen, which the hidden count leaves out. */
  past?: true;
}

export const isLive = (status: string) => status === "running" || status === "waiting" || status === "queued";

/** Every active worker under its own parent. An inactive parent stays while a worker below it is active. */
export function graphRows(tree: WorkerNode) {
  const active: Row[] = [];
  const history: AgentEntry[] = [], liveDetails: AgentEntry[] = [];
  const owners = new Set([tree.key]);
  let launched = 0;
  function visit(parent: WorkerNode, visible: Row[]) {
    for (const node of parent.children) {
      const { card, agent } = node;
      if (card) owners.add(node.key);
      const entry = agent ?? (card && cardAgent(card, parent.key));
      const listed = entry && !(card?.archivedAt && !isSubagent(card));
      let status = card ? cardLineageStatus(card, agent) : entry ? agentLineageStatus(entry) : "unavailable";
      const detail = entry && status === "waiting" && !entry.needsYou ? { ...entry, waiting: true as const } : entry;
      if (listed && detail) history.push(detail);
      const live = listed && isLive(status);
      if (live && detail) {
        if (isSubagent(card)) liveDetails.push(detail);
        else launched++;
      }
      const children: Row[] = [];
      visit(node, children);
      if (!live && !children.length) continue;
      // The sidebar's rule: a finished turn waits while its own subagents run.
      if (!live && card && !card.archivedAt && (status === "completed" || status === "idle")
        && children.some(child => !child.context && isSubagent(child.node.card))) status = "waiting";
      visible.push({ node: detail ? { ...node, agent: detail } : node, status, children,
        ...(live ? {} : { context: true, ...(listed ? { past: true } : {}) }) });
    }
  }
  function filterSubagents(rows: readonly Row[]): Row[] {
    return rows.flatMap((row): Row[] => {
      const children = filterSubagents(row.children);
      if (isSubagent(row.node.card) && !row.context) return [{ ...row, children }];
      return children.length ? [{ ...row, children, context: true }] : [];
    });
  }
  visit(tree, active);
  return { active, subs: filterSubagents(active), launched, history, liveDetails, owners };
}
