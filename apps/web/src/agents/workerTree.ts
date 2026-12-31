import type { ThreadCard } from "@goat2/contracts-rs";
import { matchesThreadParent, resolveLauncherOwnerKey, threadKey } from "../host/threadIdentity.ts";
import { childLifecycle } from "./lineageStatus.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import { nativeRunKey, type AgentEntry } from "./model.ts";

export interface WorkerNode {
  key: string;
  card?: ThreadCard;
  agent?: AgentEntry;
  children: WorkerNode[];
}

export function isDelegatedChild(card: ThreadCard, parentKey: string, cards: Readonly<Record<string, ThreadCard>>, localNodeId?: string | null) {
  return card.parent === null && card.launchedBy?.via === "delegate_task"
    && (!card.launchedBy.kind || card.launchedBy.kind === "launch")
    && matchesThreadParent(card, parentKey, cards, { localNodeId });
}

export const isSubagent = (card?: ThreadCard) => !card || !!card.parent || card.launchedBy?.via === "delegate_task";

export function cardAgent(child: ThreadCard, parentThreadId: string): AgentEntry {
  const archived = child.archivedAt !== null;
  const activeRunId = child.activeRunId ?? null;
  const updatedMs = Date.parse(child.updatedAt);
  const remotePeerLabel = child.machine?.name.trim() || child.machine?.nodeId;
  return {
    key: `thread:${threadKey(child.id, child.machine)}`, origin: "app_owned", parentThreadId,
    childThreadId: child.id, viewThreadId: threadKey(child.id, child.machine), itemId: null, runId: activeRunId,
    driver: child.engine.providerInstanceId || null, subagentId: null, title: child.title, task: null,
    providerInstanceId: child.engine.providerInstanceId, model: child.engine.modelSelection.model, effort: null,
    lifecycle: childLifecycle(child),
    needsYou: !archived && cardNeedsYouCount(child) > 0,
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
  const parents = new Map<WorkerNode, WorkerNode>();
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
    }
    (parents.get(node) ?? tree).children.push(node);
  }
  return tree;
}
