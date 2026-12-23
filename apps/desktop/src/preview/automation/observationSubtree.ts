// The subtree of one node in an observation, for observe({ scope }) and observe({ rootRef }).
type TreeNodeRef = { readonly frameId: string; readonly backendNodeId: number; readonly parentBackendNodeId: number | null };
const nodeKey = (frameId: string, backendNodeId: number): string => `${frameId}:${backendNodeId}`;

/** The frame a bare backend node id means: ids repeat across processes, and the tab's own frames come first. */
export const frameOfNode = (elements: ReadonlyArray<TreeNodeRef>, backendNodeId: number): string | undefined =>
  elements.find((el) => el.backendNodeId === backendNodeId || el.parentBackendNodeId === backendNodeId)?.frameId;

/** The elements at and below a node, by frame and backend node id together. */
export function elementSubtree<T extends TreeNodeRef>(
  elements: ReadonlyArray<T>,
  rootBackendNodeId: number,
  frameId: string | undefined,
): ReadonlyArray<T> {
  if (frameId === undefined) return [];
  const childrenByParent = new Map<string, string[]>();
  for (const el of elements) {
    if (el.parentBackendNodeId === null) continue;
    const parent = nodeKey(el.frameId, el.parentBackendNodeId);
    const list = childrenByParent.get(parent);
    if (list) list.push(nodeKey(el.frameId, el.backendNodeId));
    else childrenByParent.set(parent, [nodeKey(el.frameId, el.backendNodeId)]);
  }
  const allowed = new Set<string>([nodeKey(frameId, rootBackendNodeId)]);
  // A Set yields the keys added while it is walked.
  for (const key of allowed) for (const child of childrenByParent.get(key) ?? []) allowed.add(child);
  return elements.filter((el) => allowed.has(nodeKey(el.frameId, el.backendNodeId)));
}
