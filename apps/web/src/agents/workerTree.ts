import type { ThreadCard } from "@goat2/contracts-rs";
import { matchesThreadParent, resolveLauncherOwnerKey, threadKey } from "../host/threadIdentity.ts";
import type { AgentEntry } from "./model.ts";

export interface WorkerNode {
  key: string;
  card?: ThreadCard;
  agent?: AgentEntry;
  children: WorkerNode[];
}

export function workerTree(
  root: ThreadCard,
  cards: Readonly<Record<string, ThreadCard>>,
  entries: readonly AgentEntry[],
  localNodeId: string | null,
): WorkerNode {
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
    const launched = !card.parent && launcher?.via !== "delegate_task";
    if (launched && card.archivedAt !== null) continue;
    if (!matchesThreadParent(card, parent, cards, {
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

  const native = new Map<string, WorkerNode>();
  const byItem = new Map<string, WorkerNode>();
  const byTask = new Map<string, WorkerNode>();
  const scope = (agent: AgentEntry, id: string) => JSON.stringify([agent.driver, agent.runId, id]);
  for (const agent of entries) {
    if (agent.parentThreadId !== rootKey) continue;
    if (agent.origin === "app_owned") {
      const node = reachable.get(agent.viewThreadId ?? agent.childThreadId ?? "");
      if (node && node !== tree) node.agent = agent;
      continue;
    }
    const child = agent.childThreadId && threadKey(agent.childThreadId, root.machine);
    const linked = child ? reachable.get(child) : undefined;
    const node = linked ?? { key: agent.key, agent, children: [] };
    native.set(agent.key, node);
    if (agent.itemId) byItem.set(scope(agent, agent.itemId), node);
    if (agent.subagentId) byTask.set(scope(agent, agent.subagentId), node);
  }
  const parents = new Map<WorkerNode, WorkerNode>();
  for (const node of native.values()) {
    const agent = node.agent;
    if (node.card || !agent) continue;
    const parent = (agent.workflowKey && native.get(agent.workflowKey))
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
