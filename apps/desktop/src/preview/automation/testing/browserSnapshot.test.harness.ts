import type { DomSnapshot } from "../ObservationDraftBuilder.ts";

interface NodeSpec {
  type: 1 | 3 | 9 | 11;
  parent: number;
  laidOut?: boolean;
  name?: string;
  attrs?: Record<string, string>;
  text?: string;
  value?: string;
  bounds?: [number, number, number, number];
  paintOrder?: number;
  contentDoc?: number;
  styles?: Partial<Record<"visibility" | "security" | "modify" | "cursor" | "pointerEvents" |
    "opacity" | "position" | "backgroundColor", string>>;
}

interface FrameSpec {
  url: string;
  frameId: string;
  nodes: readonly NodeSpec[];
  scrollOffsetX?: number;
  scrollOffsetY?: number;
}

export function body(frameId: string, url: string, ...children: NodeSpec[]): FrameSpec {
  return { frameId, url, nodes: [{ type: 9, parent: -1 }, { type: 1, name: "BODY", parent: 0 }, ...children] };
}

// CDP uses one string table and one sequence of backend IDs across all documents.
// Older captures carry only the first three styles and no paint orders.
export function snapshot(docs: FrameSpec[], backend = 1, rich = false): DomSnapshot {
  const strings: string[] = [];
  const intern = (value: string) => {
    const index = strings.indexOf(value);
    return index < 0 ? strings.push(value) - 1 : index;
  };
  const documents = docs.map(({ nodes, url, frameId, ...scroll }) => {
    const nodeIndex = nodes.flatMap((n, i) => n.laidOut !== false && (n.type === 1 || n.type === 3) ? [i] : []);
    const visible = nodeIndex.map(i => nodes[i]!);
    const content = nodes.flatMap((n, i) => n.contentDoc === undefined ? [] : [i]);
    const inputs = nodes.flatMap((n, i) => n.value === undefined ? [] : [i]);
    return {
      ...scroll, documentURL: intern(url), frameId: intern(frameId),
      nodes: {
        parentIndex: nodes.map(n => n.parent),
        nodeType: nodes.map(n => n.type),
        nodeName: nodes.map(n => intern(n.name ?? (n.type === 3 ? "#text" : "#document"))),
        backendNodeId: nodes.map(() => backend++),
        attributes: nodes.map(n => Object.entries(n.attrs ?? {}).flatMap(([k, v]) => [intern(k), intern(v)])),
        inputValue: { index: inputs, value: inputs.map(i => intern(nodes[i]!.value!)) },
        contentDocumentIndex: { index: content, value: content.map(i => nodes[i]!.contentDoc!) },
      },
      layout: {
        nodeIndex,
        styles: visible.map(({ styles: s }) => [
          s?.visibility ?? "visible", s?.security ?? "none", s?.modify ?? "read-only",
          s?.cursor ?? "auto", s?.pointerEvents ?? "auto", s?.opacity ?? "1",
          s?.position ?? "static", s?.backgroundColor ?? "transparent",
        ].slice(0, rich ? 8 : 3).map(intern)),
        bounds: visible.map((n, i) => n.bounds ?? [10, nodeIndex[i]! * 20, 120, rich ? 20 : 18]),
        text: visible.map(n => n.type === 3 ? intern(n.text ?? "") : -1),
        ...(rich ? { paintOrders: visible.map((n, i) => n.paintOrder ?? nodeIndex[i]! + 1) } : {}),
      },
    };
  });
  return { strings, documents };
}
