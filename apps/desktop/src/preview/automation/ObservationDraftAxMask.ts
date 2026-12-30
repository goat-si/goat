// What an observation may take from accessible names and from text the page draws as dots (-webkit-text-security).
import { omitEditableDerivedAxNames } from "@goat2/browser-core";
import { NOT_TYPED_INPUTS, SNAPSHOT_STYLES, type AxNode, type DomSnapshot } from "./ObservationDraftBuilder.ts";

type SnapshotDocument = DomSnapshot["documents"][number];

/** Dotted text is masked wherever it stands. This bounds what is also remembered, to mask it in other output of the thread. */
const MAX_REMEMBERED_TEXTS = 16;
const MAX_REMEMBERED_CHARS = 256;

export interface SecuredText {
  /** Text nodes drawn as dots. */
  readonly nodes: ReadonlySet<number>;
  /** Their short texts, each node's and that of every run of neighbours, since a page can split one secret over several. */
  readonly values: ReadonlyArray<string>;
}

const NO_TEXT: SecuredText = { nodes: new Set(), values: [] };

interface MaskedAxNode extends AxNode {
  /** The name before it was dropped: it still tells whether a field is a secret one, and is never shown. */
  readonly droppedName?: string;
}

export const isDrawnAsDots = (textSecurity: string): boolean => textSecurity !== "" && textSecurity !== "none";

/** The name that decides whether a field is a secret one. */
export const fieldLabelOf = (ax: MaskedAxNode | undefined): string | null => {
  const label = ax?.droppedName ?? ax?.name?.value;
  return typeof label === "string" ? label : null;
};

function securedTextOf(doc: SnapshotDocument, strings: ReadonlyArray<string>): SecuredText {
  const nodes = new Set<number>();
  const values = new Set<string>();
  const style = SNAPSHOT_STYLES.indexOf("-webkit-text-security");
  const at = (index: number | undefined): string => strings[index ?? -1] ?? "";
  const remember = (text: string): void => {
    const value = text.replace(/\s+/g, " ").trim();
    if (value.length <= MAX_REMEMBERED_CHARS && values.size < MAX_REMEMBERED_TEXTS) values.add(value);
  };
  let run: string[] = [];
  const endRun = (): void => {
    if (run.length > 1) remember(run.join(""));
    run = [];
  };
  const drawn = doc.layout.nodeIndex.map((node, entry) => [node, entry] as const).sort(([a], [b]) => a - b);
  for (const [node, entry] of drawn) {
    if (doc.nodes.nodeType?.[node] !== 3 || nodes.has(node)) continue;
    // Chromium lays such text out as dots already. Its own characters are in the document.
    const text = at(doc.nodes.nodeValue?.[node]) || at(doc.layout.text[entry]);
    if (!isDrawnAsDots(at(doc.layout.styles[entry]?.[style]))) {
      if (text.trim() !== "") endRun();
      continue;
    }
    run.push(text);
    if (text.trim() === "") continue;
    nodes.add(node);
    remember(text);
  }
  endRun();
  return { nodes, values: [...values] };
}

function attributeOf({ strings }: DomSnapshot, { nodes }: SnapshotDocument, node: number, name: string): string | undefined {
  const attributes = nodes.attributes?.[node] ?? [];
  for (let at = 0; at + 1 < attributes.length; at += 2) if (strings[attributes[at] as number]?.toLowerCase() === name) return strings[attributes[at + 1] as number] ?? "";
  return undefined;
}

/** What an author wrote about an element itself. A title may repeat dotted text, so it is left out where there is some. */
export function authoredName(attribute: (name: string) => string | undefined, nearDots: boolean): string {
  const written = (nearDots ? ["aria-label", "alt"] : ["aria-label", "title", "alt"]).map((name) => attribute(name)?.trim() ?? "");
  return written.find((text) => text !== "") ?? "";
}

/** The authored names of elements whose computed name had to go. */
function authoredNames(snapshot: DomSnapshot, wanted: ReadonlySet<number>, secured: ReadonlyArray<SecuredText>): ReadonlyMap<number, string> {
  const names = new Map<number, string>();
  for (const [index, doc] of snapshot.documents.entries()) {
    doc.nodes.backendNodeId?.forEach((backendId, node) => {
      if (!wanted.has(backendId)) return;
      names.set(backendId, authoredName((name) => attributeOf(snapshot, doc, node, name), (secured[index] ?? NO_TEXT).nodes.size > 0));
    });
  }
  return names;
}

/** Whether a person types into this element. In a hidden part of the page the accessibility tree does not say that they are fields. */
function isTypedField(snapshot: DomSnapshot, doc: SnapshotDocument, node: number): boolean {
  if (doc.nodes.nodeType?.[node] !== 1) return false;
  const tag = snapshot.strings[doc.nodes.nodeName?.[node] ?? -1]?.toUpperCase();
  if (tag === "INPUT") return !NOT_TYPED_INPUTS.has(attributeOf(snapshot, doc, node, "type")?.toLowerCase() ?? "text");
  return tag === "TEXTAREA" || /\b(?:textbox|searchbox)\b/i.test(attributeOf(snapshot, doc, node, "role") ?? "") || (attributeOf(snapshot, doc, node, "contenteditable") ?? "false") !== "false";
}

/** Every AX node, without the names built from fields or dotted text. withheld: the backend ids of both. */
function maskNames(snapshot: DomSnapshot, ax: ReadonlyArray<AxNode>, withheld: ReadonlySet<number | undefined>, secured: ReadonlyArray<SecuredText>): ReadonlyArray<MaskedAxNode> {
  const masked: MaskedAxNode[] = [];
  const dropped = new Set<number>();
  // Node ids and label references hold within one frame's tree.
  for (const nodes of Map.groupBy(ax, (node) => node.frameId).values()) {
    omitEditableDerivedAxNames(nodes, (node) => withheld.has(node.backendDOMNodeId)).forEach((node, index) => {
      const before = nodes[index]?.name?.value;
      if (typeof before !== "string" || before === node.name?.value) return void masked.push(node);
      masked.push({ ...node, droppedName: before });
      if (node.backendDOMNodeId !== undefined) dropped.add(node.backendDOMNodeId);
    });
  }
  if (dropped.size === 0) return masked;
  const authored = authoredNames(snapshot, dropped, secured);
  return masked.map((node) => (node.droppedName === undefined ? node : { ...node, name: { value: authored.get(node.backendDOMNodeId ?? -1) ?? "" } }));
}

export interface MaskedSources {
  readonly axOf: (frameId: string, backendNodeId: number) => MaskedAxNode | undefined;
  /** The dotted text of a document of the snapshot. */
  readonly securedText: (documentIndex: number) => SecuredText;
}

export function maskObservationSources(snapshot: DomSnapshot, ax: ReadonlyArray<AxNode>): MaskedSources {
  const secured = snapshot.documents.map((doc) => securedTextOf(doc, snapshot.strings));
  const withheld = new Set<number | undefined>();
  snapshot.documents.forEach((doc, index) => {
    const dotted = (secured[index] ?? NO_TEXT).nodes;
    const typed = new Set<number>();
    // A parent stands before its children, so the text of an editor is found through it.
    doc.nodes.backendNodeId?.forEach((backendId, node) => {
      if (typed.has(doc.nodes.parentIndex?.[node] ?? -1) || isTypedField(snapshot, doc, node)) typed.add(node);
      if (typed.has(node) || dotted.has(node)) withheld.add(backendId);
    });
  });
  const byFrame = new Map<string, MaskedAxNode>();
  const byBackendId = new Map<number, MaskedAxNode>();
  const key = (frameId: string, backendNodeId: number): string => frameId + "\u0000" + backendNodeId;
  for (const node of maskNames(snapshot, ax, withheld, secured)) {
    if (typeof node.backendDOMNodeId !== "number" || node.ignored) continue;
    if (node.frameId) byFrame.set(key(node.frameId, node.backendDOMNodeId), node);
    else byBackendId.set(node.backendDOMNodeId, node);
  }
  return {
    axOf: (frameId, backendNodeId) => byFrame.get(key(frameId, backendNodeId)) ?? byBackendId.get(backendNodeId),
    securedText: (documentIndex) => secured[documentIndex] ?? NO_TEXT,
  };
}
